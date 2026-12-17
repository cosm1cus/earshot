/**
 * Thin wrapper over the Tauri backend. Outside Tauri (plain `npm run dev` in a
 * browser) a scripted demo backend is used instead, so the overlay can be
 * designed and reviewed without audio or models.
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

export interface Api {
  getStatus(): Promise<Status | null>;
  start(sources: Source[], speakers: boolean, save: boolean): Promise<StartInfo>;
  stop(): Promise<void>;
  openTranscripts(): Promise<void>;
  setClickThrough(enabled: boolean): Promise<void>;
  takeNotices(): Promise<string[]>;
  autostartRequested(): Promise<boolean>;
  closeWindow(): Promise<void>;
  hideWindow(): Promise<void>;
  on<T>(event: string, handler: (payload: T) => void): Promise<void>;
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
  closeWindow: () => getCurrentWindow().close(),
  hideWindow: () => getCurrentWindow().hide(),
  on: async (event, handler) => {
    await tauriListen(event, (e) => handler(e.payload as never));
  },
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

function demoApi(): Api {
  const handlers = new Map<string, ((p: unknown) => void)[]>();
  const emit = (event: string, payload: unknown) => handlers.get(event)?.forEach((h) => h(payload));
  let timers: number[] = [];
  let status: Status = { state: "loading", model: "nemotron-streaming-en-0.6b-560ms" };
  setTimeout(() => {
    status = { state: "ready", model: "nemotron-streaming-en-0.6b-560ms", speakers: true };
    emit("status", status);
  }, 900);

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
    timers.push(
      window.setInterval(() => emit("level", { source: "system", level: 0.15 + Math.random() * 0.6 }), 100),
    );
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
    closeWindow: async () => {},
    hideWindow: async () => {},
    on: async (event, handler) => {
      handlers.set(event, [...(handlers.get(event) ?? []), handler as (p: unknown) => void]);
    },
  };
}

export const api: Api = inTauri ? tauriApi : demoApi();
export const isDemo = !inTauri;
