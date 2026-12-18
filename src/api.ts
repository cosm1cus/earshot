/**
 * Thin wrapper over the Tauri backend. Outside Tauri (plain `npm run dev` in a
 * browser) a scripted demo backend is used instead, so every window can be
 * designed and reviewed without audio, models or an API key.
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

export type Source = "mic" | "system";

export interface CaptionEvent {
  source: Source;
  text: string;
  is_final: boolean;
  speaker: string | null;
}

export interface LevelEvent {
  source: Source;
  level: number;
}

export type Status =
  | { state: "loading"; model: string }
  | { state: "ready"; model: string; speakers: boolean }
  | { state: "error"; message: string };

export interface StartInfo {
  devices: string[];
  transcript: string | null;
  speakers: boolean;
}

export interface AiConfig {
  model: string;
  mode: "manual" | "auto";
  length: "brief" | "detailed";
  language: "auto" | "en" | "uk";
  scenario: string | null;
  hide_from_capture: boolean;
}

export interface KeyStatus {
  present: boolean;
  hint: string | null;
}

export interface Usage {
  requests: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  cost_usd: number;
}

export type AiEvent =
  | { kind: "start"; id: number; trigger: "manual" | "question"; question: string | null; scenario: string | null; model: string }
  | { kind: "delta"; id: number; text: string }
  | { kind: "done"; id: number; usage: Usage; cost_usd: number }
  | { kind: "error"; id: number; message: string };

export interface ScenarioInfo {
  name: string;
  modified: number;
  size: number;
}

export interface Api {
  getStatus(): Promise<Status | null>;
  start(sources: Source[], speakers: boolean, save: boolean): Promise<StartInfo>;
  stop(): Promise<void>;
  openTranscripts(): Promise<void>;
  setClickThrough(enabled: boolean): Promise<void>;
  takeNotices(): Promise<string[]>;
  autostartRequested(): Promise<boolean>;
  quit(): Promise<void>;
  hideWindow(): Promise<void>;
  on<T>(event: string, handler: (payload: T) => void): Promise<void>;
  // AI assistant
  aiGetConfig(): Promise<AiConfig>;
  aiSetConfig(config: AiConfig): Promise<void>;
  aiKeyStatus(): Promise<KeyStatus>;
  aiSetKey(key: string): Promise<KeyStatus>;
  aiClearKey(): Promise<KeyStatus>;
  aiTestKey(): Promise<void>;
  aiAskNow(): Promise<void>;
  aiUsage(): Promise<Usage>;
  // Scenarios
  scenariosList(): Promise<ScenarioInfo[]>;
  scenarioRead(name: string): Promise<string>;
  scenarioSave(name: string, content: string, oldName: string | null): Promise<string>;
  scenarioDelete(name: string): Promise<void>;
  scenarioTemplate(): Promise<string>;
  openScenariosFolder(): Promise<void>;
  openSettings(): Promise<void>;
  openUrl(url: string): Promise<void>;
}

const inTauri = "__TAURI_INTERNALS__" in window;

const tauriApi: Api = {
  getStatus: () => tauriInvoke<Status | null>("get_status"),
  start: (sources, speakers, save) => tauriInvoke<StartInfo>("start", { sources, speakers, save }),
  stop: () => tauriInvoke("stop"),
  openTranscripts: () => tauriInvoke("open_transcripts"),
  setClickThrough: (enabled) => tauriInvoke("set_click_through", { enabled }),
  takeNotices: () => tauriInvoke<string[]>("take_notices"),
  autostartRequested: () => tauriInvoke<boolean>("autostart_requested"),
  quit: () => tauriInvoke("quit"),
  hideWindow: () => getCurrentWindow().hide(),
  on: async (event, handler) => {
    await tauriListen(event, (e) => handler(e.payload as never));
  },
  aiGetConfig: () => tauriInvoke<AiConfig>("ai_get_config"),
  aiSetConfig: (config) => tauriInvoke("ai_set_config", { config }),
  aiKeyStatus: () => tauriInvoke<KeyStatus>("ai_key_status"),
  aiSetKey: (key) => tauriInvoke<KeyStatus>("ai_set_key", { key }),
  aiClearKey: () => tauriInvoke<KeyStatus>("ai_clear_key"),
  aiTestKey: () => tauriInvoke("ai_test_key"),
  aiAskNow: () => tauriInvoke("ai_ask_now"),
  aiUsage: () => tauriInvoke<Usage>("ai_usage"),
  scenariosList: () => tauriInvoke<ScenarioInfo[]>("scenarios_list"),
  scenarioRead: (name) => tauriInvoke<string>("scenario_read", { name }),
  scenarioSave: (name, content, oldName) => tauriInvoke<string>("scenario_save", { name, content, oldName }),
  scenarioDelete: (name) => tauriInvoke("scenario_delete", { name }),
  scenarioTemplate: () => tauriInvoke<string>("scenario_template"),
  openScenariosFolder: () => tauriInvoke("open_scenarios_folder"),
  openSettings: () => tauriInvoke("open_settings"),
  openUrl: (url) => tauriInvoke("open_url", { url }),
};

/* ------------------------------------------------------------------ demo -- */

const DEMO_SCRIPT: [string, string][] = [
  ["Speaker 1", "Good morning everyone, thanks for joining the quarterly review."],
  ["Speaker 2", "Thanks. Before we start, can everyone see my screen?"],
  ["Speaker 1", "Yes, the sales dashboard is up and it looks great."],
  ["Speaker 3", "Quick question on the forecast: are we including the new stores in the baseline?"],
  ["Speaker 2", "We are, starting from next month, with a separate seasonality profile."],
  ["Speaker 1", "Perfect. Let's walk through the numbers region by region."],
];

const DEMO_ANSWER =
  "Yes — the new stores are in the baseline from next month, with their own seasonality profile, so they won't skew the existing regions. I can share the per-store split after the call.";

function demoApi(): Api {
  const handlers = new Map<string, ((p: unknown) => void)[]>();
  const emit = (event: string, payload: unknown) => handlers.get(event)?.forEach((h) => h(payload));
  let timers: number[] = [];
  let status: Status = { state: "loading", model: "nemotron-streaming-en-0.6b-560ms" };
  setTimeout(() => {
    status = { state: "ready", model: "nemotron-streaming-en-0.6b-560ms", speakers: true };
    emit("status", status);
  }, 900);

  let config: AiConfig = {
    model: "claude-opus-5-5",
    mode: "manual",
    length: "brief",
    language: "auto",
    scenario: "Sales call",
    hide_from_capture: true,
  };
  let key: KeyStatus = { present: false, hint: null };
  const usage: Usage = { requests: 0, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: 0 };
  const scenarios = new Map<string, string>([
    ["Job interview", "# Goal\nInterview for a Senior Product Manager role.\n\n# About me\n- 7 years in product.\n"],
    ["Sales call", "# Goal\nDiscovery call with a retail chain. Book a demo.\n\n# Key facts\n- Pilot: 8 weeks, fixed price.\n"],
  ]);
  let askId = 0;

  const play = (speakers: boolean) => {
    let line = 0;
    const speakLine = () => {
      const [speaker, sentence] = DEMO_SCRIPT[line % DEMO_SCRIPT.length];
      const words = sentence.split(" ");
      words.forEach((_, i) => {
        timers.push(
          window.setTimeout(() => {
            emit("caption", { source: "system", text: words.slice(0, i + 1).join(" "), is_final: false, speaker: null });
          }, 280 * i),
        );
      });
      timers.push(
        window.setTimeout(() => {
          emit("caption", { source: "system", text: sentence, is_final: true, speaker: speakers ? speaker : null });
          line++;
          timers.push(window.setTimeout(speakLine, 900));
        }, 280 * words.length + 500),
      );
    };
    timers.push(window.setTimeout(speakLine, 600));
    timers.push(window.setInterval(() => emit("level", { source: "system", level: 0.15 + Math.random() * 0.6 }), 100));
  };

  const streamAnswer = (question: string | null) => {
    const id = ++askId;
    emit("ai", { kind: "start", id, trigger: question ? "question" : "manual", question, scenario: config.scenario, model: config.model });
    const words = DEMO_ANSWER.split(" ");
    words.forEach((w, i) =>
      setTimeout(() => emit("ai", { kind: "delta", id, text: (i ? " " : "") + w }), 500 + 60 * i),
    );
    setTimeout(() => {
      usage.requests++;
      usage.input_tokens += 1450;
      usage.output_tokens += 70;
      usage.cache_read_tokens += 620;
      usage.cost_usd += 0.0074;
      emit("ai", { kind: "done", id, usage: { ...usage }, cost_usd: 0.0074 });
    }, 600 + 60 * words.length);
  };

  return {
    getStatus: async () => status,
    start: async (sources, speakers) => {
      play(speakers);
      return {
        devices: sources.map((s) => (s === "mic" ? "MacBook Air Microphone" : "Headphones (Demo)")),
        transcript: "Documents/Live Captions/2026-12-17_14-00-00.txt",
        speakers,
      };
    },
    stop: async () => {
      timers.forEach((t) => {
        clearTimeout(t);
        clearInterval(t);
      });
      timers = [];
    },
    openTranscripts: async () => {},
    setClickThrough: async (enabled) => emit("click-through", enabled),
    takeNotices: async () => [],
    autostartRequested: async () => new URLSearchParams(location.search).has("autostart"),
    quit: async () => {},
    hideWindow: async () => {},
    on: async (event, handler) => {
      handlers.set(event, [...(handlers.get(event) ?? []), handler as (p: unknown) => void]);
      // The answer card preview shows a suggestion straight away.
      if (event === "ai" && new URLSearchParams(location.search).has("demo-answer")) {
        setTimeout(() => streamAnswer("Are we including the new stores in the baseline?"), 400);
      }
    },
    aiGetConfig: async () => ({ ...config }),
    aiSetConfig: async (c) => {
      config = { ...c };
      emit("ai-config", config);
    },
    aiKeyStatus: async () => key,
    aiSetKey: async (k) => {
      if (!k.startsWith("sk-ant-")) throw "This doesn't look like an Anthropic API key (it starts with sk-ant-)";
      key = { present: true, hint: `${k.slice(0, 7)}…${k.slice(-4)}` };
      return key;
    },
    aiClearKey: async () => (key = { present: false, hint: null }),
    aiTestKey: async () => {
      if (!key.present) throw "No API key saved";
    },
    aiAskNow: async () => streamAnswer(null),
    aiUsage: async () => ({ ...usage }),
    scenariosList: async () =>
      [...scenarios.entries()].map(([name, body]) => ({ name, modified: Date.now() / 1000, size: body.length })),
    scenarioRead: async (name) => scenarios.get(name) ?? "",
    scenarioSave: async (name, content, oldName) => {
      if (oldName && oldName !== name) scenarios.delete(oldName);
      scenarios.set(name, content);
      return name;
    },
    scenarioDelete: async (name) => void scenarios.delete(name),
    scenarioTemplate: async () => "# Goal\n\n# About me\n\n# Key facts\n\n# How to answer\n\n# Avoid\n",
    openScenariosFolder: async () => {},
    openSettings: async () => void window.open("/settings.html", "_blank"),
    openUrl: async (url) => void window.open(url, "_blank"),
  };
}

export const api: Api = inTauri ? tauriApi : demoApi();
export const isDemo = !inTauri;
