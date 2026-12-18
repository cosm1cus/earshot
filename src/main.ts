import { api, isDemo, type AiEvent, type CaptionEvent, type LevelEvent, type Source, type Status } from "./api";
import { hydrateIcons, icon } from "./icons";

/* --------------------------------------------------------------- state -- */

type SourceChoice = Source | "both";

interface Settings {
  fontSize: number;
  source: SourceChoice;
  speakers: boolean;
  save: boolean;
  opacity: number; // background opacity, 0..100
  lines: number; // finished lines kept on screen
}

const SETTINGS_KEY = "live-captions-settings";
const DEFAULTS: Settings = { fontSize: 28, source: "system", speakers: true, save: true, opacity: 82, lines: 3 };
const SPEAKER_COLORS = ["#34d399", "#fbbf24", "#f472b6", "#a78bfa", "#38bdf8", "#fb923c", "#2dd4bf", "#e879f9"];
const IS_MAC = navigator.userAgent.includes("Mac");

const settings: Settings = loadSettings();
let status: Status | null = null;
let running = false;
let busy = false;
let speakersAvailable = false;
let autostartDone = false;
let level = 0;
const finals: { speaker: string | null; text: string; at: number }[] = [];
const partials = new Map<Source, string>();

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const panel = $<HTMLDivElement>("panel");
const captionsEl = $<HTMLElement>("captions");
const toggleBtn = $<HTMLButtonElement>("toggle");
const speakersBtn = $<HTMLButtonElement>("speakers");
const saveBtn = $<HTMLButtonElement>("save");
const settingsBtn = $<HTMLButtonElement>("settings-btn");
const settingsEl = $<HTMLElement>("settings");
const liveEl = $<HTMLElement>("live");
const toastEl = $<HTMLElement>("toast");
const lockBadge = $<HTMLElement>("lock-badge");
const sourceButtons = Array.from(document.querySelectorAll<HTMLButtonElement>(".segmented button"));

function loadSettings(): Settings {
  try {
    return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "{}") };
  } catch {
    return { ...DEFAULTS };
  }
}

function saveSettings() {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch {
    /* storage unavailable: settings just won't persist */
  }
}

/* ------------------------------------------------------------- helpers -- */

const hotkey = (key: string) =>
  IS_MAC ? `<kbd>⌘</kbd><kbd>⇧</kbd><kbd>${key}</kbd>` : `<kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>${key}</kbd>`;
const hotkeyText = (key: string) => (IS_MAC ? `⌘⇧${key}` : `Ctrl+Shift+${key}`);

function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}

function speakerColor(name: string): string {
  if (name === "You") return "#60a5fa";
  if (name === "Them") return SPEAKER_COLORS[0];
  const n = parseInt(name.replace(/\D+/g, ""), 10);
  return SPEAKER_COLORS[((Number.isNaN(n) ? 1 : n) - 1) % SPEAKER_COLORS.length];
}

let toastTimer: number | undefined;
function toast(message: string, kind: "info" | "ok" | "error" = "info", ms = 3500) {
  const glyph = kind === "error" ? "alert" : kind === "ok" ? "check" : "";
  toastEl.className = kind;
  toastEl.innerHTML = `${glyph ? icon(glyph, 15) : ""}<span>${escapeHtml(message)}</span>`;
  toastEl.title = message;
  toastEl.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toastEl.hidden = true), ms);
}

/* ------------------------------------------------------------ settings -- */

function setFill(input: HTMLInputElement) {
  const pct = ((Number(input.value) - Number(input.min)) / (Number(input.max) - Number(input.min))) * 100;
  input.style.setProperty("--fill", `${pct}%`);
}

function applySettings() {
  const root = document.documentElement.style;
  root.setProperty("--caption-size", `${settings.fontSize}px`);
  root.setProperty("--panel-alpha", String(settings.opacity / 100));
  for (const b of sourceButtons) b.setAttribute("aria-checked", String(b.dataset.source === settings.source));
  speakersBtn.setAttribute("aria-pressed", String(settings.speakers && speakersAvailable));
  saveBtn.setAttribute("aria-pressed", String(settings.save));

  const bind: [string, number, string][] = [
    ["font-size", settings.fontSize, `${settings.fontSize}`],
    ["opacity", settings.opacity, `${settings.opacity}%`],
    ["lines", settings.lines, `${settings.lines}`],
  ];
  for (const [id, value, label] of bind) {
    const input = $<HTMLInputElement>(id);
    input.value = String(value);
    setFill(input);
    $<HTMLOutputElement>(`${id}-out`).textContent = label;
  }
}

function update(change: Partial<Settings>) {
  Object.assign(settings, change);
  applySettings();
  saveSettings();
  render();
}

function openSettings(open: boolean) {
  settingsEl.hidden = !open;
  settingsBtn.setAttribute("aria-expanded", String(open));
  panel.classList.toggle("show-controls", open || !running);
}

/* ------------------------------------------------------------- render -- */

function lineHtml(speaker: string | null, text: string, kind: "final" | "fresh" | "partial"): string {
  const chip = speaker
    ? `<span class="who" style="--chip:${speakerColor(speaker)}">${escapeHtml(speaker)}</span>`
    : "";
  return `<p class="line ${kind}">${chip}${escapeHtml(text)}</p>`;
}

function stateHtml(): string {
  if (!status || status.state === "loading") {
    return `<div class="state"><strong>Loading speech model…</strong><span>Takes a few seconds on first start.</span><div class="progress"></div></div>`;
  }
  if (status.state === "error") {
    return `<div class="state error"><strong>Can't start captions</strong><span>${escapeHtml(status.message)}</span></div>`;
  }
  if (running) {
    return `<div class="state"><span class="listening"><span class="bars"><i></i><i></i><i></i><i></i></span><strong>Listening…</strong></span><span>Captions appear as soon as someone speaks.</span></div>`;
  }
  return `<div class="state"><strong>Ready for live captions</strong><span>Pick a source and press Start, or ${hotkey("K")} from anywhere.</span></div>`;
}

/** Drops whole old lines that do not fit, instead of showing them cut in half. */
function fitLines() {
  const style = getComputedStyle(captionsEl);
  const room = captionsEl.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
  const gap = parseFloat(style.rowGap) || 0;
  const used = () =>
    Array.from(captionsEl.children).reduce((h, el) => h + (el as HTMLElement).offsetHeight + gap, -gap);
  while (captionsEl.childElementCount > 1 && used() > room) captionsEl.firstElementChild?.remove();
}

function render() {
  // Only a line finished a moment ago animates in; re-renders must not replay it.
  const now = performance.now();
  const lines = finals
    .slice(-settings.lines)
    .map((f) => lineHtml(f.speaker, f.text, now - f.at < 120 ? "fresh" : "final"));
  for (const text of partials.values()) if (text) lines.push(lineHtml(null, text, "partial"));
  captionsEl.innerHTML = lines.length ? lines.join("") : stateHtml();
  fitLines();
}

function renderToggle() {
  toggleBtn.disabled = busy || status?.state !== "ready";
  toggleBtn.classList.toggle("running", running);
  toggleBtn.innerHTML = `${icon(running ? "stop" : "play", 14)}<span class="label">${running ? "Stop" : "Start"}</span>`;
  toggleBtn.title = `${running ? "Stop" : "Start"} captions (${hotkeyText("K")})`;
  for (const b of sourceButtons) b.disabled = running;
  speakersBtn.disabled = running || !speakersAvailable;
  saveBtn.disabled = running;
  liveEl.hidden = !running;
  panel.classList.toggle("show-controls", !running || !settingsEl.hidden);
}

function renderMeter() {
  const bars = liveEl.querySelectorAll<HTMLElement>(".meter i");
  // Perceptual scale: speech peaks sit around 0.05..0.6.
  const lit = Math.round(Math.min(1, Math.sqrt(level) * 1.25) * bars.length);
  bars.forEach((bar, i) => {
    bar.classList.toggle("on", i < lit);
    bar.classList.toggle("hot", i < lit && i === bars.length - 1);
  });
}

/* ------------------------------------------------------------- events -- */

function onCaption(c: CaptionEvent) {
  if (c.is_final) {
    partials.delete(c.source);
    finals.push({ speaker: c.speaker, text: c.text, at: performance.now() });
    while (finals.length > 50) finals.shift();
  } else if (c.text) {
    partials.set(c.source, c.text);
  } else {
    partials.delete(c.source);
  }
  render();
}

function onStatus(s: Status | null) {
  if (!s) return;
  status = s;
  if (s.state === "ready") {
    speakersAvailable = s.speakers;
    speakersBtn.title = s.speakers ? "Label speakers by voice" : "Speaker model not found";
    applySettings();
    if (!running && !autostartDone) {
      autostartDone = true;
      api.autostartRequested().then((yes) => {
        if (yes) void toggle();
      });
    }
  }
  renderToggle();
  render();
}

function onLevel(e: LevelEvent) {
  level = Math.max(e.level, level * 0.6);
  renderMeter();
}

async function toggle() {
  if (busy || status?.state !== "ready") return;
  busy = true;
  renderToggle();
  try {
    if (running) {
      await api.stop();
      running = false;
      partials.clear();
      level = 0;
      renderMeter();
      toast("Captions stopped");
    } else {
      const sources: Source[] = settings.source === "both" ? ["system", "mic"] : [settings.source];
      const info = await api.start(sources, settings.speakers && speakersAvailable, settings.save);
      running = true;
      openSettings(false);
      toast(`Listening to ${info.devices.join(" + ")}${info.transcript ? " · saving transcript" : ""}`, "ok");
    }
  } catch (e) {
    toast(String(e), "error", 6000);
  } finally {
    busy = false;
    renderToggle();
    render();
  }
}

let badgeTimer: number | undefined;
function onClickThrough(locked: boolean) {
  document.body.classList.toggle("locked", locked);
  openSettings(false);
  window.clearTimeout(badgeTimer);
  lockBadge.classList.remove("fade");
  lockBadge.hidden = !locked;
  if (locked) badgeTimer = window.setTimeout(() => lockBadge.classList.add("fade"), 3500);
}

/* --------------------------------------------------------------- init -- */

window.addEventListener("DOMContentLoaded", async () => {
  // Browser preview (npm run dev): fake desktop behind the overlay, scripted captions.
  document.body.classList.toggle("demo", isDemo && !new URLSearchParams(location.search).has("bare"));
  hydrateIcons();
  lockBadge.querySelector("span")!.innerHTML = `Click-through on · ${hotkey("L")} to unlock`;
  $<HTMLButtonElement>("lock").title = `Click-through mode (${hotkeyText("L")} to unlock)`;
  $<HTMLButtonElement>("ask").title = `Suggest a reply with AI (${hotkeyText("J")})`;
  applySettings();
  renderToggle();
  render();
  window.addEventListener("resize", render);

  toggleBtn.addEventListener("click", toggle);
  for (const b of sourceButtons) b.addEventListener("click", () => update({ source: b.dataset.source as SourceChoice }));
  speakersBtn.addEventListener("click", () => update({ speakers: !settings.speakers }));
  saveBtn.addEventListener("click", () => update({ save: !settings.save }));
  $("clear").addEventListener("click", () => {
    finals.length = 0;
    partials.clear();
    render();
  });
  $("lock").addEventListener("click", () => api.setClickThrough(true));
  $("hide").addEventListener("click", () => api.hideWindow());
  $("close").addEventListener("click", () => api.quit());
  $("prefs").addEventListener("click", () => api.openSettings());
  $("ask").addEventListener("click", () => api.aiAskNow().catch((e) => toast(String(e), "error", 6000)));

  settingsBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    openSettings(!!settingsEl.hidden);
  });
  settingsEl.addEventListener("click", (e) => e.stopPropagation());
  document.addEventListener("click", () => openSettings(false));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") openSettings(false);
  });
  $<HTMLInputElement>("font-size").addEventListener("input", (e) =>
    update({ fontSize: Number((e.target as HTMLInputElement).value) }),
  );
  $<HTMLInputElement>("opacity").addEventListener("input", (e) =>
    update({ opacity: Number((e.target as HTMLInputElement).value) }),
  );
  $<HTMLInputElement>("lines").addEventListener("input", (e) =>
    update({ lines: Number((e.target as HTMLInputElement).value) }),
  );

  await api.on<CaptionEvent>("caption", onCaption);
  await api.on<Status>("status", onStatus);
  await api.on<LevelEvent>("level", onLevel);
  await api.on<boolean>("click-through", onClickThrough);
  await api.on<null>("toggle-capture", () => void toggle());
  // Short notices (device switches) flash by; warnings stay long enough to read.
  await api.on<string>("notice", (msg) => (msg.length > 60 ? toast(msg, "error", 10000) : toast(msg)));
  await api.on<null>("panic", () => {
    running = false;
    finals.length = 0;
    partials.clear();
    level = 0;
    renderMeter();
    openSettings(false);
    renderToggle();
    render();
  });
  await api.on<AiEvent>("ai", (e) => {
    const askBtn = $<HTMLButtonElement>("ask");
    if (e.kind === "start") askBtn.classList.add("busy");
    if (e.kind === "done" || e.kind === "error") askBtn.classList.remove("busy");
  });
  for (const notice of await api.takeNotices()) toast(notice, "error", 6000);
  // The model may have finished loading before we subscribed.
  onStatus(await api.getStatus());
});
