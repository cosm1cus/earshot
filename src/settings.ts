import {
  api,
  type AiConfig,
  type AiEvent,
  type DownloadProgress,
  type KeyStatus,
  type Provider,
  type ScenarioInfo,
  type Usage,
} from "./api";
import { hydrateIcons } from "./icons";

const IS_MAC = navigator.userAgent.includes("Mac");
const PROVIDERS: Record<Provider, { name: string; keyUrl: string; keyPage: string }> = {
  anthropic: { name: "Anthropic", keyUrl: "https://platform.claude.com/settings/keys", keyPage: "platform.claude.com → API keys" },
  openai: { name: "OpenAI", keyUrl: "https://platform.openai.com/api-keys", keyPage: "platform.openai.com → API keys" },
  gemini: { name: "Google", keyUrl: "https://aistudio.google.com/apikey", keyPage: "aistudio.google.com → API keys" },
};
const MAX_CHARS = 40_000;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let config: AiConfig;

/* -------------------------------------------------------------- helpers -- */

let toastTimer: number | undefined;
function toast(message: string, error = false) {
  const el = $("toast");
  el.textContent = message;
  el.className = error ? "error" : "";
  el.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (el.hidden = true), 3200);
}

async function saveConfig(change: Partial<AiConfig>) {
  config = { ...config, ...change };
  try {
    await api.aiSetConfig(config);
  } catch (e) {
    toast(String(e), true);
  }
  renderConfig();
}

function showTab(tab: string) {
  document.querySelectorAll<HTMLButtonElement>(".tab").forEach((b) =>
    b.setAttribute("aria-selected", String(b.dataset.tab === tab)),
  );
  document.querySelectorAll<HTMLElement>(".page").forEach((p) => (p.hidden = p.id !== `tab-${tab}`));
  // Open the active (or first) scenario rather than an empty editor.
  if (tab === "scenarios" && selected === null) {
    const first = config?.scenario ?? scenarios[0]?.name;
    if (first) void openScenario(first);
  }
}

const fmt = (n: number) => n.toLocaleString("en-US");

/* ------------------------------------------------------------------ AI -- */

function renderConfig() {
  const provider = config.provider;
  document
    .querySelectorAll<HTMLButtonElement>("[data-provider]")
    .forEach((b) => b.setAttribute("aria-checked", String(b.dataset.provider === provider)));
  $("model-anthropic").hidden = provider !== "anthropic";
  $("model-openai").hidden = provider !== "openai";
  $("model-gemini").hidden = provider !== "gemini";
  const info = PROVIDERS[provider];
  $("key-title").textContent = `${info.name === "Google" ? "Gemini" : info.name} API key`;
  $("key-sent-to").textContent = provider === "openai" ? "the endpoint you set" : info.name;
  $("key-where").innerHTML = `Create a key at <a href="#" id="key-link">${info.keyPage}</a>.`;
  $("key-link").addEventListener("click", (e) => {
    e.preventDefault();
    api.openUrl(info.keyUrl).catch(() => {});
  });
  $<HTMLInputElement>("key-input").placeholder = provider === "anthropic" ? "sk-ant-…" : "API key";
  for (const [id, value] of [
    ["openai-url", config.openai_base_url],
    ["openai-model", config.openai_model],
    ["gemini-url", config.gemini_base_url],
    ["gemini-model", config.gemini_model],
  ] as const) {
    const input = $<HTMLInputElement>(id);
    if (document.activeElement !== input) input.value = value;
  }
  document.querySelectorAll<HTMLInputElement>('input[name="screenshot"]').forEach((r) => (r.checked = r.value === config.screenshot));
  document.querySelectorAll<HTMLInputElement>('input[name="speech"]').forEach((r) => (r.checked = r.value === config.speech_language));
  $("u-cost-label").textContent = provider === "anthropic" ? "estimated cost" : "cost (see your provider)";
  document.querySelectorAll<HTMLInputElement>('input[name="mode"]').forEach((r) => (r.checked = r.value === config.mode));
  document.querySelectorAll<HTMLInputElement>('input[name="model"]').forEach((r) => (r.checked = r.value === config.model));
  document
    .querySelectorAll<HTMLButtonElement>("[data-length]")
    .forEach((b) => b.setAttribute("aria-checked", String(b.dataset.length === config.length)));
  $<HTMLSelectElement>("language").value = config.language;
  $<HTMLInputElement>("hide-capture").checked = config.hide_from_capture;
  const terms = $<HTMLTextAreaElement>("terms");
  if (document.activeElement !== terms) terms.value = config.term_fixes;
  renderScenarioList();
}

function renderKey(status: KeyStatus) {
  const badge = $("key-state");
  badge.className = `badge${status.present ? " on" : ""}`;
  badge.textContent = status.present ? `Saved · ${status.hint}` : "No key";
  $<HTMLButtonElement>("key-test").disabled = !status.present;
  $<HTMLButtonElement>("key-remove").disabled = !status.present;
}

function keyMessage(text: string, ok: boolean) {
  const el = $("key-msg");
  el.textContent = text;
  el.className = `msg ${ok ? "ok" : "error"}`;
  el.hidden = false;
}

function renderUsage(u: Usage) {
  $("u-req").textContent = fmt(u.requests);
  $("u-in").textContent = fmt(u.input_tokens + u.cache_read_tokens + u.cache_write_tokens);
  $("u-cache").textContent = fmt(u.cache_read_tokens);
  $("u-out").textContent = fmt(u.output_tokens);
  $("u-cost").textContent = config?.provider === "anthropic" ? `$${u.cost_usd.toFixed(u.cost_usd < 1 ? 3 : 2)}` : "—";
}

function renderSpeech() {
  document.querySelectorAll<HTMLInputElement>('input[name="speech"]').forEach((r) => (r.checked = r.value === config.speech_language));
}

function showDownload(mb: number) {
  $("dl-row").hidden = false;
  $("dl-text").textContent = `The multilingual model needs a one-time download (${mb} MB).`;
  $("dl-bar").style.width = "0";
  $<HTMLButtonElement>("dl-btn").hidden = false;
  $<HTMLButtonElement>("dl-btn").disabled = false;
  $<HTMLButtonElement>("dl-btn").textContent = "Download";
}

/* ----------------------------------------------------------- scenarios -- */

let scenarios: ScenarioInfo[] = [];
let selected: string | null = null; // name of the scenario in the editor ("" = new, unsaved)
let savedBody = "";
let savedName = "";

const nameInput = () => $<HTMLInputElement>("sc-name");
const bodyInput = () => $<HTMLTextAreaElement>("sc-body");
const dirty = () => selected !== null && (bodyInput().value !== savedBody || nameInput().value.trim() !== savedName);

function renderScenarioList() {
  const list = $("sc-list");
  list.innerHTML = "";
  const none = document.createElement("li");
  none.className = "none";
  none.innerHTML = `<span class="name">No scenario</span>${config?.scenario ? "" : '<span class="active">Active</span>'}`;
  none.title = "Answer from the transcript only";
  none.addEventListener("click", () => saveConfig({ scenario: null }));
  list.append(none);
  for (const s of scenarios) {
    const li = document.createElement("li");
    li.setAttribute("role", "option");
    li.setAttribute("aria-selected", String(s.name === selected));
    const name = document.createElement("span");
    name.className = "name";
    name.textContent = s.name;
    li.append(name);
    if (config?.scenario === s.name) {
      const badge = document.createElement("span");
      badge.className = "active";
      badge.textContent = "Active";
      li.append(badge);
    }
    li.addEventListener("click", () => openScenario(s.name));
    list.append(li);
  }
  renderEditor();
}

function renderEditor() {
  const editor = document.querySelector<HTMLElement>(".editor")!;
  editor.classList.toggle("disabled", selected === null);
  const chars = bodyInput().value.length;
  const info = selected === null ? "Pick a scenario or create a new one" : `${fmt(chars)} / ${fmt(MAX_CHARS)} characters`;
  $("sc-info").textContent = dirty() ? `${info} · unsaved changes` : info;
  $<HTMLButtonElement>("sc-save").disabled = !dirty();
  const use = $<HTMLButtonElement>("sc-use");
  const active = !!selected && config?.scenario === selected && selected === savedName;
  use.classList.toggle("on", active);
  use.textContent = active ? "✓ Used for answers" : "Use for answers";
  use.disabled = !selected || selected === "";
  $<HTMLButtonElement>("sc-delete").disabled = !selected;
}

async function loadScenarios() {
  try {
    scenarios = await api.scenariosList();
  } catch (e) {
    toast(String(e), true);
  }
  renderScenarioList();
}

async function openScenario(name: string) {
  if (dirty() && !confirm("Discard unsaved changes?")) return;
  try {
    savedBody = await api.scenarioRead(name);
  } catch (e) {
    toast(String(e), true);
    return;
  }
  selected = name;
  savedName = name;
  nameInput().value = name;
  bodyInput().value = savedBody;
  renderScenarioList();
}

async function newScenario() {
  if (dirty() && !confirm("Discard unsaved changes?")) return;
  selected = "";
  savedName = "";
  savedBody = "";
  nameInput().value = "";
  bodyInput().value = await api.scenarioTemplate();
  renderScenarioList();
  nameInput().focus();
}

async function saveScenario() {
  const name = nameInput().value.trim();
  if (!name) {
    toast("Give the scenario a name", true);
    nameInput().focus();
    return;
  }
  try {
    const saved = await api.scenarioSave(name, bodyInput().value, selected || null);
    selected = saved;
    savedName = saved;
    savedBody = bodyInput().value;
    nameInput().value = saved;
    config = await api.aiGetConfig();
    await loadScenarios();
    toast("Scenario saved");
  } catch (e) {
    toast(String(e), true);
  }
}

async function deleteScenario() {
  if (selected === null) return;
  if (selected === "") {
    selected = null;
    renderScenarioList();
    return;
  }
  if (!confirm(`Delete the scenario “${selected}”? The file will be removed.`)) return;
  try {
    await api.scenarioDelete(selected);
    selected = null;
    nameInput().value = "";
    bodyInput().value = "";
    savedBody = "";
    savedName = "";
    config = await api.aiGetConfig();
    await loadScenarios();
    toast("Scenario deleted");
  } catch (e) {
    toast(String(e), true);
  }
}

/* ---------------------------------------------------------------- init -- */

window.addEventListener("DOMContentLoaded", async () => {
  hydrateIcons();
  const hk = (k: string) => (IS_MAC ? `⌘⇧${k}` : `Ctrl+Shift+${k}`);
  document.querySelectorAll(".hk-j").forEach((el) => (el.textContent = hk("J")));
  document.querySelectorAll(".hk-k").forEach((el) => (el.textContent = hk("K")));
  document.querySelectorAll(".hk-l").forEach((el) => (el.textContent = hk("L")));
  document.querySelectorAll(".hk-x").forEach((el) => (el.textContent = hk("X")));
  document.querySelectorAll<HTMLElement>(".mac-only").forEach((el) => (el.hidden = !IS_MAC));
  document.querySelector(".os-store")!.textContent = IS_MAC ? "the macOS Keychain" : "Windows Credential Manager";

  document.querySelectorAll<HTMLButtonElement>(".tab").forEach((b) => b.addEventListener("click", () => showTab(b.dataset.tab!)));

  config = await api.aiGetConfig();
  renderConfig();
  renderKey(await api.aiKeyStatus(config.provider));
  renderUsage(await api.aiUsage());
  await loadScenarios();
  const initialTab = new URLSearchParams(location.search).get("tab");
  if (initialTab) showTab(initialTab);

  // AI settings
  document.querySelectorAll<HTMLInputElement>('input[name="mode"]').forEach((r) =>
    r.addEventListener("change", () => saveConfig({ mode: r.value as AiConfig["mode"] })),
  );
  document.querySelectorAll<HTMLInputElement>('input[name="model"]').forEach((r) =>
    r.addEventListener("change", () => saveConfig({ model: r.value })),
  );
  document.querySelectorAll<HTMLButtonElement>("[data-length]").forEach((b) =>
    b.addEventListener("click", () => saveConfig({ length: b.dataset.length as AiConfig["length"] })),
  );
  $<HTMLSelectElement>("language").addEventListener("change", (e) =>
    saveConfig({ language: (e.target as HTMLSelectElement).value as AiConfig["language"] }),
  );
  $<HTMLInputElement>("hide-capture").addEventListener("change", (e) =>
    saveConfig({ hide_from_capture: (e.target as HTMLInputElement).checked }),
  );
  $<HTMLTextAreaElement>("terms").addEventListener("change", (e) =>
    saveConfig({ term_fixes: (e.target as HTMLTextAreaElement).value }),
  );

  // Provider and endpoints
  document.querySelectorAll<HTMLButtonElement>("[data-provider]").forEach((b) =>
    b.addEventListener("click", async () => {
      await saveConfig({ provider: b.dataset.provider as Provider });
      $("key-msg").hidden = true;
      renderKey(await api.aiKeyStatus(config.provider));
    }),
  );
  const bindText = (id: string, key: "openai_base_url" | "openai_model" | "gemini_base_url" | "gemini_model") =>
    $<HTMLInputElement>(id).addEventListener("change", (e) => saveConfig({ [key]: (e.target as HTMLInputElement).value }));
  bindText("openai-url", "openai_base_url");
  bindText("openai-model", "openai_model");
  bindText("gemini-url", "gemini_base_url");
  bindText("gemini-model", "gemini_model");
  document.querySelectorAll<HTMLInputElement>('input[name="screenshot"]').forEach((r) =>
    r.addEventListener("change", () => saveConfig({ screenshot: r.value as AiConfig["screenshot"] })),
  );

  // API key (for the selected provider)
  const keyInput = $<HTMLInputElement>("key-input");
  $("key-reveal").addEventListener("click", () => {
    keyInput.type = keyInput.type === "password" ? "text" : "password";
  });
  const saveKey = async () => {
    if (!keyInput.value.trim()) return keyMessage("Paste your API key first.", false);
    try {
      renderKey(await api.aiSetKey(config.provider, keyInput.value));
      keyInput.value = "";
      keyInput.type = "password";
      keyMessage("Key saved. Checking it…", true);
      await api.aiTestKey(config.provider);
      keyMessage("Key saved and working.", true);
    } catch (e) {
      keyMessage(String(e), false);
    }
  };
  $("key-save").addEventListener("click", saveKey);
  keyInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") saveKey();
  });
  $("key-test").addEventListener("click", async () => {
    keyMessage("Checking…", true);
    try {
      await api.aiTestKey(config.provider);
      keyMessage("Connection works.", true);
    } catch (e) {
      keyMessage(String(e), false);
    }
  });
  $("key-remove").addEventListener("click", async () => {
    if (!confirm("Remove the saved API key from this computer?")) return;
    renderKey(await api.aiClearKey(config.provider));
    keyMessage("Key removed.", true);
  });

  // Speech language and the multilingual model download
  document.querySelectorAll<HTMLInputElement>('input[name="speech"]').forEach((r) =>
    r.addEventListener("change", async () => {
      const lang = r.value as "en" | "multi";
      const models = await api.speechModels();
      if (lang === "multi" && !models.multi_installed) {
        renderSpeech(); // keep English selected until the model is here
        showDownload(models.download_mb);
        return;
      }
      try {
        await api.setSpeechLanguage(lang);
        toast(lang === "multi" ? "Switching to multilingual recognition…" : "Switching to English…");
      } catch (e) {
        toast(String(e), true);
      }
    }),
  );
  $("dl-btn").addEventListener("click", async () => {
    $<HTMLButtonElement>("dl-btn").disabled = true;
    $("dl-text").textContent = "Starting download…";
    await api.downloadMultiModel();
  });
  await api.on<DownloadProgress>("model-download", async (p) => {
    const row = $("dl-row");
    row.hidden = false;
    if (p.state === "running") {
      $("dl-text").textContent = `Downloading ${Math.round(p.done / 1e6)} / ${Math.round(p.total / 1e6)} MB`;
      $("dl-bar").style.width = `${(100 * p.done) / p.total}%`;
      $<HTMLButtonElement>("dl-btn").disabled = true;
    } else if (p.state === "done") {
      $("dl-bar").style.width = "100%";
      $("dl-text").textContent = "Downloaded. Switching…";
      $<HTMLButtonElement>("dl-btn").hidden = true;
      await api.setSpeechLanguage("multi");
      setTimeout(() => (row.hidden = true), 1500);
    } else {
      $("dl-text").textContent = `Download failed: ${p.message}`;
      $<HTMLButtonElement>("dl-btn").disabled = false;
      $<HTMLButtonElement>("dl-btn").textContent = "Retry";
    }
  });
  const models = await api.speechModels();
  if (models.downloading) showDownload(models.download_mb);

  // Scenarios
  $("sc-new").addEventListener("click", newScenario);
  $("sc-folder").addEventListener("click", () => api.openScenariosFolder().catch((e) => toast(String(e), true)));
  $("sc-save").addEventListener("click", saveScenario);
  $("sc-delete").addEventListener("click", deleteScenario);
  $("sc-use").addEventListener("click", async () => {
    if (!selected) return;
    if (dirty()) await saveScenario();
    await saveConfig({ scenario: selected });
    toast(`Answers now use “${selected}”`);
  });
  nameInput().addEventListener("input", renderEditor);
  bodyInput().addEventListener("input", renderEditor);
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
      e.preventDefault();
      if (dirty()) saveScenario();
    }
  });
  window.addEventListener("focus", loadScenarios); // files may be edited outside the app

  await api.on<AiEvent>("ai", (e) => {
    if (e.kind === "done") renderUsage(e.usage);
  });
  await api.on<AiConfig>("ai-config", (c) => {
    config = c;
    renderConfig();
  });
});
