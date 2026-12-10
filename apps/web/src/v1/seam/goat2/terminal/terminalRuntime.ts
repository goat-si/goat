// What the multiplexer knows about each terminal beyond the host's summary (Part 7 MUX-3 §3-§4), read off its output
// stream in this window: the verified OSC 7 liveCwd (nested ssh guarded), the program's OSC title, shell-integration
// command marks, the exit code and signal, the last activity, a bounded tail of output, and Needs-you escalations
// behind the six gates of @goat2/client evaluateNeedsYou. History replay (a new attach) rebuilds cwd and title but
// never escalates. Manual titles persist per terminal in localStorage.
import {
  applyOsc7,
  createOscScanner,
  EMPTY_TERMINAL_CWD,
  evaluateNeedsYou,
  NEEDS_YOU_INITIAL,
  NEEDS_YOU_QUIET_MS,
  stripAnsi,
  type NeedsYouPaneState,
  type NeedsYouReason,
  type NeedsYouSignal,
  type OscScanner,
  type TerminalCwdState,
} from "@goat2/client";
import { terminalFocusedAndVisible } from "./terminalSurfaces";

export type TerminalRuntimeStatus = "starting" | "running" | "exited" | "error";

export interface TerminalNeedsYou {
  readonly reason: NeedsYouReason;
  readonly text: string;
  readonly at: number;
}

export interface TerminalRuntime {
  readonly status: TerminalRuntimeStatus;
  readonly everLive: boolean;
  readonly cwd: TerminalCwdState;
  readonly oscTitle: string | null;
  readonly manualTitle: string | null;
  readonly lastActivityAt: number | null;
  readonly exitCode: number | null;
  readonly signal: number | null;
  /** An OSC 133 command is running (shell integration seen and no done mark yet). */
  readonly commandRunning: boolean;
  readonly needsYou: TerminalNeedsYou | null;
  readonly muted: boolean;
}

export const EMPTY_TERMINAL_RUNTIME: TerminalRuntime = {
  status: "starting", everLive: false, cwd: EMPTY_TERMINAL_CWD, oscTitle: null, manualTitle: null,
  lastActivityAt: null, exitCode: null, signal: null, commandRunning: false, needsYou: null, muted: false,
};

/** Raw output kept per terminal for "Attach last 50 lines" and the waiting-for-input check. */
export const TERMINAL_TAIL_CHARS = 32 * 1024;
export const MANUAL_TITLES_KEY = "goat:terminal-titles:v1";

interface Entry {
  runtime: TerminalRuntime;
  readonly scanner: OscScanner;
  tail: string;
  commandStartedAt: number | null;
  gate: NeedsYouPaneState;
  quietTimer: ReturnType<typeof setTimeout> | undefined;
}

export interface TerminalNeedsYouEvent extends TerminalNeedsYou {
  readonly threadId: string;
  readonly terminalId: string;
}

export interface TerminalRuntimeDeps {
  readonly now: () => number;
  readonly focusedAndVisible: (threadId: string, terminalId: string) => boolean;
  readonly storage: Pick<Storage, "getItem" | "setItem"> | null;
}

function browserStorage(): Pick<Storage, "getItem" | "setItem"> | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function createTerminalRuntimeStore(deps: TerminalRuntimeDeps) {
  const entries = new Map<string, Entry>();
  const listeners = new Set<() => void>();
  const needsYouListeners = new Set<(event: TerminalNeedsYouEvent) => void>();
  let manualTitles: Record<string, string> | null = null;
  let revision = 0;
  const keyOf = (threadId: string, terminalId: string) => threadId + "\n" + terminalId;

  function titles(): Record<string, string> {
    if (manualTitles !== null) return manualTitles;
    try {
      const parsed: unknown = JSON.parse(deps.storage?.getItem(MANUAL_TITLES_KEY) ?? "{}");
      manualTitles = parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
        ? Object.fromEntries(Object.entries(parsed).filter((pair): pair is [string, string] => typeof pair[1] === "string"))
        : {};
    } catch {
      manualTitles = {};
    }
    return manualTitles;
  }

  function entry(threadId: string, terminalId: string): Entry {
    const key = keyOf(threadId, terminalId);
    let found = entries.get(key);
    if (!found) {
      found = {
        runtime: { ...EMPTY_TERMINAL_RUNTIME, manualTitle: titles()[key] ?? null },
        scanner: createOscScanner(), tail: "", commandStartedAt: null, gate: NEEDS_YOU_INITIAL, quietTimer: undefined,
      };
      entries.set(key, found);
    }
    return found;
  }

  function emit() {
    revision += 1;
    for (const listener of listeners) listener();
  }

  function set(target: Entry, patch: Partial<TerminalRuntime>) {
    const before = target.runtime;
    const next = { ...before, ...patch };
    if ((Object.keys(patch) as Array<keyof TerminalRuntime>).every((field) => before[field] === next[field])) return false;
    target.runtime = next;
    return true;
  }

  function signal(threadId: string, terminalId: string, target: Entry, input: NeedsYouSignal, replay: boolean) {
    const now = deps.now();
    const step = evaluateNeedsYou(target.gate, input, {
      now,
      isReplayingHistory: replay,
      focusedAndVisible: deps.focusedAndVisible(threadId, terminalId),
      muted: target.runtime.muted,
    });
    target.gate = step.state;
    if (!step.decision.escalate) return false;
    const needsYou = { reason: step.decision.reason, text: step.decision.text, at: now };
    set(target, { needsYou });
    for (const listener of needsYouListeners) listener({ threadId, terminalId, ...needsYou });
    return true;
  }

  function lastLine(tail: string): string {
    const lines = stripAnsi(tail.slice(-1024)).split("\n");
    return lines[lines.length - 1] ?? "";
  }

  function armQuietCheck(threadId: string, terminalId: string, target: Entry) {
    clearTimeout(target.quietTimer);
    target.quietTimer = setTimeout(() => {
      target.quietTimer = undefined;
      if (target.runtime.status !== "running") return;
      const quietMs = deps.now() - (target.runtime.lastActivityAt ?? deps.now());
      if (signal(threadId, terminalId, target, { kind: "quiet_prompt", quietMs, lastLine: lastLine(target.tail) }, false)) emit();
    }, NEEDS_YOU_QUIET_MS);
  }

  return {
    /** Bumps on every change of any terminal (one subscription for lists of terminals). */
    revision: () => revision,
    get(threadId: string, terminalId: string): TerminalRuntime {
      const key = keyOf(threadId, terminalId);
      const found = entries.get(key);
      if (found) return found.runtime;
      // A renamed terminal shows its sticky title before any output arrives in this window.
      return titles()[key] !== undefined ? entry(threadId, terminalId).runtime : EMPTY_TERMINAL_RUNTIME;
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    onNeedsYou(listener: (event: TerminalNeedsYouEvent) => void) {
      needsYouListeners.add(listener);
      return () => { needsYouListeners.delete(listener); };
    },
    /** Output from the host. replay: a new attach's history (rebuilds cwd and title, never escalates). */
    output(threadId: string, terminalId: string, data: string, replay: boolean) {
      const target = entry(threadId, terminalId);
      if (replay) {
        target.scanner.reset();
        target.tail = "";
        // An older prompt check must not fire against replayed history.
        clearTimeout(target.quietTimer);
        target.quietTimer = undefined;
      }
      target.tail = (target.tail + data).slice(-TERMINAL_TAIL_CHARS);
      const now = deps.now();
      // A replay is old output: the idle clock starts when this window first sees the terminal, not at each reattach.
      const lastActivityAt = replay ? target.runtime.lastActivityAt ?? now : now;
      let changed = set(target, { status: "running", everLive: true, exitCode: null, signal: null, lastActivityAt });
      for (const event of target.scanner.scan(data)) {
        switch (event.kind) {
          case "cwd": changed = set(target, { cwd: applyOsc7(target.runtime.cwd, event) }) || changed; break;
          case "title": changed = set(target, { oscTitle: event.text }) || changed; break;
          case "command":
            if (event.phase === "start") {
              target.commandStartedAt = replay ? null : now;
              changed = set(target, { commandRunning: true }) || changed;
            } else {
              const started = target.commandStartedAt;
              target.commandStartedAt = null;
              changed = set(target, { commandRunning: false }) || changed;
              if (started !== null) changed = signal(threadId, terminalId, target, { kind: "command_done", durationMs: now - started, exitCode: event.exitCode }, replay) || changed;
            }
            break;
          case "notify":
            changed = signal(threadId, terminalId, target, { kind: "osc_notify", source: event.source, title: event.title, body: event.body }, replay) || changed;
            break;
          case "progress":
            break;
        }
      }
      if (!replay && data.length > 0) armQuietCheck(threadId, terminalId, target);
      if (changed) emit();
    },
    /** The attached session's status after a frame (a lost core reads "starting" until it reattaches). */
    status(threadId: string, terminalId: string, status: TerminalRuntimeStatus, exit?: { readonly exitCode: number | null; readonly signal: number | null }) {
      const target = entry(threadId, terminalId);
      const patch: Partial<TerminalRuntime> = { status, ...(exit ? { exitCode: exit.exitCode, signal: exit.signal, commandRunning: false } : {}) };
      if (status !== "running") { clearTimeout(target.quietTimer); target.quietTimer = undefined; }
      if (set(target, patch)) emit();
    },
    setManualTitle(threadId: string, terminalId: string, title: string | null) {
      const key = keyOf(threadId, terminalId);
      const cleaned = title?.replace(/\s+/g, " ").trim().slice(0, 128) || null;
      const all = { ...titles() };
      if (cleaned === null) delete all[key];
      else all[key] = cleaned;
      manualTitles = all;
      try {
        deps.storage?.setItem(MANUAL_TITLES_KEY, JSON.stringify(all));
      } catch {
        // Storage full or unavailable: the rename still holds for this window.
      }
      if (set(entry(threadId, terminalId), { manualTitle: cleaned })) emit();
    },
    setMuted(threadId: string, terminalId: string, muted: boolean) {
      const target = entry(threadId, terminalId);
      if (set(target, { muted, ...(muted ? { needsYou: null } : {}) })) emit();
    },
    clearNeedsYou(threadId: string, terminalId: string) {
      const target = entries.get(keyOf(threadId, terminalId));
      if (target && set(target, { needsYou: null })) emit();
    },
    /** The raw output tail (ANSI included): the chat bridge strips and caps it. */
    tail(threadId: string, terminalId: string): string {
      return entries.get(keyOf(threadId, terminalId))?.tail ?? "";
    },
    /** The terminal is gone (closed here): forget it. */
    forget(threadId: string, terminalId: string) {
      const key = keyOf(threadId, terminalId);
      const target = entries.get(key);
      if (!target) return;
      clearTimeout(target.quietTimer);
      entries.delete(key);
      emit();
    },
  };
}

export type TerminalRuntimeStore = ReturnType<typeof createTerminalRuntimeStore>;

export const terminalRuntime: TerminalRuntimeStore = createTerminalRuntimeStore({
  now: () => Date.now(),
  focusedAndVisible: terminalFocusedAndVisible,
  storage: browserStorage(),
});
