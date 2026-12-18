//! Caption text cleanup: hesitation sounds, the model's `<unk>` token, and the
//! user's term dictionary (names and jargon the model gets wrong).

/// Hesitation sounds that carry nothing in a caption. Both models write them
/// (Parakeet even on background noise); matched as whole words, case-insensitive.
const FILLERS: &[&str] = &[
    "um", "umm", "uh", "uhh", "uh-huh", "mm", "mmm", "mm-hmm", "mhm", "hmm", "hm", "er", "erm",
    "eh", "e", "е", "ее", "еее", "ем", "емм", "мм", "ммм", "хм", "угу", "э", "эм",
];

/// Characters that belong to a word (letters, digits, apostrophes as in "п'ять").
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’' | 'ʼ')
}

fn is_filler(token: &str) -> bool {
    let core = token.trim_matches(|c: char| !is_word_char(c) && c != '-');
    !core.is_empty()
        && FILLERS
            .iter()
            .any(|f| core.eq_ignore_ascii_case(f) || core.to_lowercase() == *f)
}

/// Cleans a recognized line; `None` if nothing worth showing is left.
pub fn clean(text: &str) -> Option<String> {
    // Parakeet writes `<unk>` where a dash belongs ("дистриб'ютори<unk> це великі").
    let text = text.replace("<unk>", " — ");
    let mut out: Vec<String> = Vec::new();
    for token in text.split_whitespace() {
        if is_filler(token) {
            // Keep a sentence end the filler carried ("… так, um.").
            if let Some(end) = token
                .chars()
                .last()
                .filter(|c| matches!(c, '.' | '?' | '!'))
                && let Some(prev) = out.last_mut()
            {
                if prev.ends_with(',') {
                    prev.pop();
                    prev.push(end);
                } else if !prev.ends_with(|c: char| c.is_ascii_punctuation()) {
                    prev.push(end);
                }
            }
            continue;
        }
        if token == "—"
            && out
                .last()
                .is_none_or(|p| p == "—" || p.ends_with(['.', ',', '?', '!', ':']))
        {
            continue;
        }
        out.push(token.to_string());
    }
    while out.last().is_some_and(|t| t == "—") {
        out.pop();
    }
    let mut line = out.join(" ");
    if !line.chars().any(char::is_alphanumeric) {
        return None;
    }
    // A dropped first word ("Uh, so …", "Е безмістовно …") leaves a lowercase start.
    let was_capital = text
        .chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(char::is_uppercase);
    if was_capital && let Some(first) = line.chars().next().filter(|c| c.is_lowercase()) {
        line = first.to_uppercase().chain(line.chars().skip(1)).collect();
    }
    Some(line)
}

/// The user's term dictionary, one rule per line:
/// `клод, клот, клоду → Claude` (also `->` or `=`). A word ending in `*` matches
/// any ending (`клод*`), a variant may span several words (`чат джі пі ті`),
/// `#` starts a comment.
#[derive(Default)]
pub struct Terms {
    rules: Vec<(Vec<Vec<String>>, String)>,
}

impl Terms {
    pub fn parse(spec: &str) -> Self {
        let mut rules = Vec::new();
        for line in spec.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((from, to)) = ["→", "->", "="].iter().find_map(|sep| line.split_once(sep))
            else {
                continue;
            };
            let to = to.trim();
            let variants: Vec<Vec<String>> = from
                .split(',')
                .map(|v| {
                    v.split_whitespace()
                        .map(str::to_lowercase)
                        .collect::<Vec<_>>()
                })
                .filter(|words| !words.is_empty())
                .collect();
            if !to.is_empty() && !variants.is_empty() {
                rules.push((variants, to.to_string()));
            }
        }
        Self { rules }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Replaces every variant in `text` with its term.
    pub fn apply(&self, text: &str) -> String {
        if self.rules.is_empty() {
            return text.to_string();
        }
        // Words with their byte ranges; separators stay as they are.
        let mut words: Vec<(usize, usize)> = Vec::new();
        let mut start = None;
        for (i, c) in text.char_indices() {
            match (is_word_char(c), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    words.push((s, i));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            words.push((s, text.len()));
        }
        let lower: Vec<String> = words
            .iter()
            .map(|&(a, b)| text[a..b].to_lowercase())
            .collect();
        let matches = |pattern: &str, word: &str| match pattern.strip_suffix('*') {
            Some(prefix) => word.starts_with(prefix),
            None => word == pattern,
        };

        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut i = 0;
        while i < words.len() {
            let hit = self.rules.iter().find_map(|(variants, to)| {
                variants.iter().find_map(|v| {
                    let n = v.len();
                    let fits = i + n <= words.len()
                        && v.iter().zip(&lower[i..i + n]).all(|(p, w)| matches(p, w))
                        // Words of a phrase are separated by spaces or hyphens only.
                        && (1..n).all(|k| {
                            text[words[i + k - 1].1..words[i + k].0]
                                .chars()
                                .all(|c| c.is_whitespace() || c == '-')
                        });
                    fits.then_some((n, to))
                })
            });
            match hit {
                Some((n, to)) => {
                    out.push_str(&text[copied..words[i].0]);
                    out.push_str(to);
                    copied = words[i + n - 1].1;
                    i += n;
                }
                None => i += 1,
            }
        }
        out.push_str(&text[copied..]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fillers_and_unk_are_cleaned() {
        assert_eq!(clean("Um"), None);
        assert_eq!(clean("Mm-hmm."), None);
        assert_eq!(clean("E"), None);
        assert_eq!(clean("Uh Gemini."), Some("Gemini.".into()));
        assert_eq!(
            clean("Е безмістовно, це так."),
            Some("Безмістовно, це так.".into())
        );
        assert_eq!(clean("Так, um."), Some("Так.".into()));
        assert_eq!(clean("Ну так, um, добре."), Some("Ну так, добре.".into()));
        assert_eq!(clean("Ну так um."), Some("Ну так.".into()));
        assert_eq!(
            clean("дистриб'юторами<unk> це великі"),
            Some("дистриб'юторами — це великі".into())
        );
        assert_eq!(clean("рішень<unk>"), Some("рішень".into()));
        assert_eq!(clean("Давайте так."), Some("Давайте так.".into()));
        assert_eq!(clean("Uhm, a word"), Some("Uhm, a word".into()));
    }

    #[test]
    fn terms_replace_whole_words() {
        let terms = Terms::parse(
            "# names\nклот, клод* → Claude\nчат джі пі ті, чадж піті -> ChatGPT\nшиї = ШІ\nbroken line",
        );
        assert_eq!(terms.rules.len(), 3);
        assert_eq!(
            terms.apply("Це був клот, а не Клоду."),
            "Це був Claude, а не Claude."
        );
        assert_eq!(terms.apply("номер один чадж піті."), "номер один ChatGPT.");
        assert_eq!(terms.apply("Чат-джі-пі-ті робив"), "ChatGPT робив");
        assert_eq!(
            terms.apply("використання шиї у вузьких"),
            "використання ШІ у вузьких"
        );
        // Not inside other words, not across punctuation.
        assert_eq!(terms.apply("шиїна; чадж, піті"), "шиїна; чадж, піті");
        assert_eq!(Terms::parse("").apply("клот"), "клот");
    }
}
