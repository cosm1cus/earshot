//! Scenarios: Markdown files the AI assistant leans on when suggesting replies
//! (who you are, what the call is about, facts to use, tone, things to avoid).
//! They live in `Documents/Earshot/Scenarios/<name>.md`, so they can also
//! be edited in any text editor and synced or backed up like normal files.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, anyhow};
use serde::Serialize;

#[derive(Serialize)]
pub struct ScenarioInfo {
    pub name: String,
    /// Seconds since the Unix epoch.
    pub modified: u64,
    pub size: u64,
}

/// Longest scenario sent to the model; longer files are refused when saving so
/// a stray paste cannot silently burn tokens on every request.
pub const MAX_SCENARIO_CHARS: usize = 40_000;

pub const TEMPLATE: &str = "# Goal
What this conversation is and what I want out of it.

# About me
Role, background, the facts about me the other side may ask about.

# Key facts
Numbers, names, product details, decisions — anything the answer should use.

# How to answer
Tone, length, what to emphasise. Example: confident, concrete, 2–3 sentences.

# Avoid
Topics, promises or wording to stay away from.
";

const EXAMPLES: &[(&str, &str)] = &[
    (
        "Job interview",
        "# Goal
Interview for a Senior Product Manager role. I want to come across as structured and data-driven.

# About me
- 7 years in product, last 3 as PM for a retail analytics SaaS.
- Led the forecasting module: cut stock-outs for customers by 18%.
- Managed a team of 2 PMs and worked with 3 engineering squads.

# How to answer
Use the STAR structure briefly (situation, task, action, result) with one concrete number.
Keep it to 3 sentences I can say naturally.

# Avoid
Salary numbers before the final round. Criticising previous employers.
",
    ),
    (
        "Sales call",
        "# Goal
Discovery call with a retail chain. Understand their replenishment pain and book a demo.

# Key facts
- Our product forecasts demand per store and SKU and creates replenishment orders.
- Typical results: 15–30% less overstock, 20–40% fewer out-of-stocks.
- Pilot: 8 weeks, 1 region, fixed price.

# How to answer
Ask one good follow-up question when the client describes a problem.
Handle objections with a short example from a similar customer.

# Avoid
Discounts or delivery dates — say I'll confirm by email.
",
    ),
];

/// `home` is the app's folder in Documents.
pub fn dir(home: &Path) -> PathBuf {
    home.join("Scenarios")
}

/// Creates the folder, and the example scenarios the first time.
pub fn ensure(dir: &Path) -> Result<()> {
    let fresh = !dir.exists();
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    if fresh {
        for (name, body) in EXAMPLES {
            std::fs::write(dir.join(format!("{name}.md")), body)?;
        }
    }
    Ok(())
}

/// A file name that is safe on Windows and macOS, from what the user typed.
pub fn sanitize(name: &str) -> Result<String> {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if "<>:\"/\\|?*".contains(c) || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches('.').trim().to_string();
    if cleaned.is_empty() {
        return Err(anyhow!("Scenario name is empty"));
    }
    Ok(cleaned.chars().take(80).collect())
}

fn path(dir: &Path, name: &str) -> Result<PathBuf> {
    Ok(dir.join(format!("{}.md", sanitize(name)?)))
}

pub fn list(dir: &Path) -> Result<Vec<ScenarioInfo>> {
    ensure(dir)?;
    let mut out: Vec<ScenarioInfo> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("md"))
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some(ScenarioInfo {
                name: e.path().file_stem()?.to_string_lossy().into_owned(),
                modified: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                size: meta.len(),
            })
        })
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    Ok(out)
}

pub fn read(dir: &Path, name: &str) -> Result<String> {
    let p = path(dir, name)?;
    std::fs::read_to_string(&p).with_context(|| format!("cannot read scenario '{name}'"))
}

/// Saves `content` as `name`; renames from `old_name` when it differs.
pub fn write(dir: &Path, name: &str, content: &str, old_name: Option<&str>) -> Result<String> {
    if content.chars().count() > MAX_SCENARIO_CHARS {
        return Err(anyhow!(
            "Scenario is too long ({} characters, limit {MAX_SCENARIO_CHARS}). Keep only what the answers need.",
            content.chars().count()
        ));
    }
    ensure(dir)?;
    let clean = sanitize(name)?;
    let target = dir.join(format!("{clean}.md"));
    if let Some(old) = old_name.filter(|o| sanitize(o).ok().as_deref() != Some(clean.as_str())) {
        if target.exists() {
            return Err(anyhow!("A scenario named '{clean}' already exists"));
        }
        let from = path(dir, old)?;
        if from.exists() {
            std::fs::rename(&from, &target)?;
        }
    }
    std::fs::write(&target, content).with_context(|| format!("cannot save scenario '{clean}'"))?;
    Ok(clean)
}

pub fn delete(dir: &Path, name: &str) -> Result<()> {
    let p = path(dir, name)?;
    if p.exists() {
        std::fs::remove_file(&p)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize("  Sales: call / Q4?  ").unwrap(), "Sales call Q4");
        assert!(sanitize(" ... ").is_err());
    }
}
