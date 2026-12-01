import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

type Source = "mic" | "system";

interface CaptionEvent {
  source: Source;
  text: string;
  is_final: boolean;
  speaker: string | null;
}

type Status =
  | { state: "loading"; model: string }
  | { state: "ready"; model: string; speakers: boolean }
  | { state: "error"; message: string };

interface StartInfo {
  devices: string[];
  transcript: string | null;
  speakers: boolean;
}

const MAX_FINAL_LINES = 3;
const SETTINGS_KEY = "live-captions-settings";
const SPEAKER_COLORS = ["#4ade80", "#fbbf24", "#f472b6", "#a78bfa", "#38bdf8", "#fb923c", "#2dd4bf", "#e879f9"];

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const captionsEl = $<HTMLElement>("captions");
const statusEl = $<HTMLElement>("status");
const toggleBtn = $<HTMLButtonElement>("toggle");
const sourceSel = $<HTMLSelectElement>("source");
const speakersBtn = $<HTMLButtonElement>("speakers");
const saveBtn = $<HTMLButtonElement>("save");
const lockBadge = $<HTMLElement>("lock-badge");

let running = false;
let autostartDone = false;
let busy = false;
let modelReady = false;
let speakersAvailable = false;
let badgeTimer: number | undefined;
const finals: { speaker: string | null; text: string }[] = [];
const partials = new Map<Source, string>();

interface Settings {
  fontSize: number;
  source: string;
  speakers: boolean;
  save: boolean;
}

function loadSettings(): Settings {
  const defaults: Settings = { fontSize: 28, source: "system", speakers: true, save: true };
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}") };
  } catch {
    return defaults;
  }
}

function saveSettings() {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch {
    /* storage unavailable: settings just won't persist */
  }
}

const settings = loadSettings();

function applySettings() {
  document.documentElement.style.setProperty("--caption-size", `${settings.fontSize}px`);
  sourceSel.value = settings.source;
  speakersBtn.setAttribute("aria-pressed", String(settings.speakers && speakersAvailable));
  saveBtn.setAttribute("aria-pressed", String(settings.save));
}

function setStatus(text: string, isError = false) {
  statusEl.textContent = text;
  statusEl.classList.toggle("error", isError);
  statusEl.title = text;
}

function speakerColor(name: string): string {
  if (name === "You") return "#60a5fa";
  if (name === "Them") return "#4ade80";
  const n = parseInt(name.replace(/\D+/g, ""), 10);
  return SPEAKER_COLORS[((Number.isNaN(n) ? 1 : n) - 1) % SPEAKER_COLORS.length];
}

function lineEl(speaker: string | null, text: string, partial: boolean): HTMLElement {
  const p = document.createElement("p");
  p.className = partial ? "line partial" : "line";
  if (speaker) {
    const who = document.createElement("span");
    who.className = "who";
    who.textContent = speaker;
    who.style.color = speakerColor(speaker);
    p.appendChild(who);
  }
  p.appendChild(document.createTextNode(text));
  return p;
}

/** Drops whole old lines that do not fit, instead of showing them cut in half. */
function fitLines() {
  const style = getComputedStyle(captionsEl);
  const room = captionsEl.clientHeight - parseFloat(style.paddingTop || "0") - parseFloat(style.paddingBottom || "0");
  const used = () => Array.from(captionsEl.children).reduce((h, el) => h + (el as HTMLElement).offsetHeight, 0);
  while (captionsEl.childElementCount > 1 && used() > room) {
    captionsEl.firstElementChild?.remove();
  }
}

function render() {
  captionsEl.replaceChildren();
  for (const f of finals) captionsEl.appendChild(lineEl(f.speaker, f.text, false));
  for (const text of partials.values()) {
    if (text) captionsEl.appendChild(lineEl(null, text, true));
  }
  fitLines();
  if (!captionsEl.childElementCount) {
    const hint = document.createElement("p");
    hint.className = "line hint";
    hint.textContent = running
      ? "Listening…"
      : "Hover here, pick an audio source and press Start.";
    captionsEl.appendChild(hint);
  }
}

function onCaption(c: CaptionEvent) {
  if (c.is_final) {
    partials.delete(c.source);
    finals.push({ speaker: c.speaker, text: c.text });
    while (finals.length > MAX_FINAL_LINES) finals.shift();
  } else {
    partials.set(c.source, c.text);
  }
  render();
}

function updateToggleEnabled() {
  toggleBtn.disabled = busy || !modelReady;
}

function onStatus(s: Status | null) {
  if (!s) return;
  modelReady = s.state === "ready";
  if (s.state === "loading") {
    setStatus(`Loading model ${s.model}…`);
  } else if (s.state === "ready") {
    speakersAvailable = s.speakers;
    speakersBtn.disabled = !s.speakers;
    if (!s.speakers) speakersBtn.title = "Speaker model not found (models/speaker/*.onnx)";
    applySettings();
    if (!running) setStatus(`Model: ${s.model}`);
    if (!running && !autostartDone) {
      autostartDone = true;
      invoke<boolean>("autostart_requested").then((yes) => {
        if (yes) void toggle();
      });
    }
  } else {
    setStatus(s.message, true);
  }
  updateToggleEnabled();
}

function setRunning(value: boolean) {
  running = value;
  toggleBtn.textContent = value ? "Stop" : "Start";
  toggleBtn.classList.toggle("running", value);
  for (const el of [sourceSel, speakersBtn, saveBtn]) el.disabled = value;
  if (!value) speakersBtn.disabled = !speakersAvailable;
  render();
}

async function toggle() {
  if (busy || !modelReady) return;
  busy = true;
  updateToggleEnabled();
  try {
    if (running) {
      await invoke("stop");
      partials.clear();
      setRunning(false);
      setStatus("Stopped");
    } else {
      const choice = sourceSel.value;
      const sources: Source[] = choice === "both" ? ["system", "mic"] : [choice as Source];
      const info = await invoke<StartInfo>("start", {
        sources,
        speakers: settings.speakers && speakersAvailable,
        save: settings.save,
      });
      setRunning(true);
      const parts = [`Listening: ${info.devices.join(" + ")}`];
      if (info.transcript) parts.push(`saving to ${info.transcript}`);
      setStatus(parts.join(" · "));
    }
  } catch (e) {
    setStatus(String(e), true);
  } finally {
    busy = false;
    updateToggleEnabled();
  }
}

function onClickThrough(locked: boolean) {
  document.body.classList.toggle("locked", locked);
  lockBadge.classList.add("visible");
  window.clearTimeout(badgeTimer);
  if (locked) {
    badgeTimer = window.setTimeout(() => lockBadge.classList.remove("visible"), 3000);
  } else {
    lockBadge.classList.remove("visible");
  }
}

/** Hotkeys are Cmd-based on macOS; the HTML is written with Windows labels. */
function localizeHotkeys() {
  if (!navigator.userAgent.includes("Mac")) return;
  const mac = (s: string) => s.split("Ctrl+Shift+").join("⌘⇧");
  document.querySelectorAll<HTMLElement>("[title]").forEach((el) => (el.title = mac(el.title)));
  lockBadge.textContent = mac(lockBadge.textContent ?? "");
}

window.addEventListener("DOMContentLoaded", async () => {
  localizeHotkeys();
  applySettings();
  render();
  window.addEventListener("resize", render);

  toggleBtn.addEventListener("click", toggle);
  sourceSel.addEventListener("change", () => {
    settings.source = sourceSel.value;
    saveSettings();
  });
  speakersBtn.addEventListener("click", () => {
    settings.speakers = !settings.speakers;
    applySettings();
    saveSettings();
  });
  saveBtn.addEventListener("click", () => {
    settings.save = !settings.save;
    applySettings();
    saveSettings();
  });
  $("folder").addEventListener("click", () =>
    invoke("open_transcripts").catch((e) => setStatus(String(e), true)),
  );
  $("smaller").addEventListener("click", () => {
    settings.fontSize = Math.max(14, settings.fontSize - 2);
    applySettings();
    saveSettings();
    render();
  });
  $("bigger").addEventListener("click", () => {
    settings.fontSize = Math.min(72, settings.fontSize + 2);
    applySettings();
    saveSettings();
    render();
  });
  $("clear").addEventListener("click", () => {
    finals.length = 0;
    partials.clear();
    render();
  });
  $("lock").addEventListener("click", () => invoke("set_click_through", { enabled: true }));
  $("close").addEventListener("click", () => getCurrentWindow().close());

  await listen<CaptionEvent>("caption", (e) => onCaption(e.payload));
  await listen<Status>("status", (e) => onStatus(e.payload));
  await listen<boolean>("click-through", (e) => onClickThrough(e.payload));
  await listen("toggle-capture", () => toggle());
  await listen<string>("notice", (e) => setStatus(e.payload));
  for (const notice of await invoke<string[]>("take_notices")) setStatus(notice, true);
  // The model may have finished loading before we subscribed.
  onStatus(await invoke<Status | null>("get_status"));
});
