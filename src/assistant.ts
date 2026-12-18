import { api, isDemo, type AiEvent } from "./api";
import { hydrateIcons } from "./icons";

interface Suggestion {
  id: number;
  question: string | null;
  scenario: string | null;
  model: string;
  text: string;
  done: boolean;
  error: string | null;
  cost: number | null;
  screenshot: boolean;
}

const MODEL_NAMES: Record<string, string> = {
  "claude-opus-5-5": "Opus 5.5",
  "claude-sonnet-5-5": "Sonnet 5.5",
  "claude-haiku-5-5": "Haiku 5.5",
};
const shortModel = (m: string) => MODEL_NAMES[m] ?? (m.length > 28 ? `${m.slice(0, 26)}…` : m);
const IS_MAC = navigator.userAgent.includes("Mac");
const HISTORY = 20;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const card = $<HTMLElement>("card");
const answerEl = $<HTMLElement>("answer");
const questionEl = $<HTMLElement>("question");
const scenarioEl = $<HTMLElement>("scenario");
const metaEl = $<HTMLElement>("meta");
const navEl = $<HTMLElement>("nav");
const posEl = $<HTMLElement>("pos");
const copyBtn = $<HTMLButtonElement>("copy");
const againBtn = $<HTMLButtonElement>("again");

const history: Suggestion[] = [];
let shown = -1; // index into history

function current(): Suggestion | undefined {
  return history[shown];
}

function render() {
  const s = current();
  card.classList.toggle("writing", !!s && !s.done && !s.error);
  navEl.hidden = history.length < 2;
  posEl.textContent = `${shown + 1}/${history.length}`;
  $<HTMLButtonElement>("prev").disabled = shown <= 0;
  $<HTMLButtonElement>("next").disabled = shown >= history.length - 1;

  if (!s) {
    scenarioEl.hidden = true;
    questionEl.hidden = true;
    answerEl.innerHTML = `<span class="hint">Press <b>${IS_MAC ? "⌘⇧J" : "Ctrl+Shift+J"}</b> or <b>Ask AI</b> on the captions bar to get a reply suggestion.</span>`;
    metaEl.textContent = "";
    copyBtn.disabled = true;
    return;
  }
  scenarioEl.hidden = !s.scenario;
  scenarioEl.textContent = s.scenario ?? "";
  scenarioEl.title = s.scenario ? `Scenario: ${s.scenario}` : "";
  questionEl.hidden = !s.question;
  questionEl.textContent = s.question ? `“${s.question}”` : "";
  questionEl.title = s.question ?? "";

  if (s.error) {
    answerEl.innerHTML = "";
    if (s.text) answerEl.append(document.createTextNode(s.text + "\n\n"));
    const err = document.createElement("span");
    err.className = "error";
    err.textContent = s.error;
    answerEl.append(err);
  } else if (!s.text) {
    answerEl.innerHTML = `<span class="thinking"><span class="dots"><i></i><i></i><i></i></span>Thinking…</span>`;
  } else {
    answerEl.textContent = s.text;
  }

  const parts = [shortModel(s.model)];
  if (s.screenshot) parts.push("with screen");
  if (s.cost !== null) parts.push(`$${s.cost < 0.01 ? s.cost.toFixed(4) : s.cost.toFixed(3)}`);
  if (!s.done && !s.error) parts.push("writing…");
  metaEl.textContent = parts.join(" · ");
  copyBtn.disabled = !s.text;
  againBtn.disabled = !s.done && !s.error;
}

function onAi(e: AiEvent) {
  if (e.kind === "start") {
    history.push({
      id: e.id,
      question: e.question,
      scenario: e.scenario,
      model: e.model,
      text: "",
      done: false,
      error: null,
      cost: null,
      screenshot: e.screenshot,
    });
    while (history.length > HISTORY) history.shift();
    shown = history.length - 1;
  } else {
    const s = history.find((h) => h.id === e.id);
    if (!s) return;
    if (e.kind === "delta") s.text += e.text;
    if (e.kind === "done") {
      s.done = true;
      s.text = s.text.trim();
      s.cost = e.cost_usd;
    }
    if (e.kind === "error") s.error = e.message;
  }
  render();
  if (e.kind === "delta") answerEl.scrollTop = answerEl.scrollHeight;
}

window.addEventListener("DOMContentLoaded", async () => {
  document.body.classList.toggle("demo", isDemo && !new URLSearchParams(location.search).has("bare"));
  hydrateIcons();
  render();

  $("close").addEventListener("click", () => api.hideWindow());
  $("prev").addEventListener("click", () => {
    shown = Math.max(0, shown - 1);
    render();
  });
  $("next").addEventListener("click", () => {
    shown = Math.min(history.length - 1, shown + 1);
    render();
  });
  copyBtn.addEventListener("click", async () => {
    const s = current();
    if (!s?.text) return;
    await navigator.clipboard.writeText(s.text);
    copyBtn.classList.add("ok");
    copyBtn.querySelector("span")!.textContent = "Copied";
    setTimeout(() => {
      copyBtn.classList.remove("ok");
      copyBtn.querySelector("span")!.textContent = "Copy";
    }, 1400);
  });
  againBtn.addEventListener("click", () =>
    api.aiAskNow().catch((err) => {
      history.push({ id: -Date.now(), question: null, scenario: null, model: "", text: "", done: true, error: String(err), cost: null, screenshot: false });
      shown = history.length - 1;
      render();
    }),
  );
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") api.hideWindow();
  });

  await api.on<AiEvent>("ai", onAi);
  await api.on<null>("panic", () => {
    history.length = 0;
    shown = -1;
    render();
  });
});
