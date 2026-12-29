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
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";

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
/** Max terminal runtime entries retained in memory (LRU evicted, preferring non-running entries). */
export const MAX_TERMINAL_RUNTIME_ENTRIES = 128;
/** Minimum interval between lastActivityAt-only store emits so 100-500Hz PTY bursts do not thrash subscribers. */
export const TERMINAL_ACTIVITY_EMIT_INTERVAL_MS = 1_000;
export const MANUAL_TITLES_KEY = "goat:terminal-titles:v1";

interface Entry {
  runtime: TerminalRuntime;
  readonly scanner: OscScanner;
  /** Chunk ring buffer for the bounded output tail (avoids copying 32 KiB strings on every PTY chunk). */
  tailChunks: string[];
  tailHead: number;
  tailChars: number;
  /** Exact timestamp of the latest live output chunk (used for quiet prompt detection even when emit is coalesced). */
  lastOutputAt: number | null;
  commandStartedAt: number | null;
  gate: NeedsYouPaneState;
  quietTimer: ReturnType<typeof setTimeout> | undefined;
}

function clearTail(target: Entry): void {
  target.tailChunks = [];
  target.tailHead = 0;
  target.tailChars = 0;
}

function appendTail(target: Entry, data: string): void {
  if (data.length === 0) return;
  if (data.length >= TERMINAL_TAIL_CHARS) {
    target.tailChunks = [data.slice(-TERMINAL_TAIL_CHARS)];
    target.tailHead = 0;
    target.tailChars = TERMINAL_TAIL_CHARS;
    return;
  }
  target.tailChunks.push(data);
  target.tailChars += data.length;
  while (target.tailHead < target.tailChunks.length - 1) {
    const first = target.tailChunks[target.tailHead] as string;
    if (target.tailChars - first.length < TERMINAL_TAIL_CHARS) break;
    target.tailChars -= first.length;
    target.tailChunks[target.tailHead] = "";
    target.tailHead += 1;
  }
  if (target.tailHead >= 32 && target.tailHead * 2 >= target.tailChunks.length) {
    target.tailChunks = target.tailChunks.slice(target.tailHead);
    target.tailHead = 0;
  }
}

function materializeTail(target: Entry): string {
  const count = target.tailChunks.length - target.tailHead;
  if (count <= 0) return "";
  if (count === 1) {
    const only = target.tailChunks[target.tailHead] as string;
    return only.length > TERMINAL_TAIL_CHARS ? only.slice(-TERMINAL_TAIL_CHARS) : only;
  }
  const joined = (target.tailHead === 0 ? target.tailChunks : target.tailChunks.slice(target.tailHead)).join("");
  const capped = joined.length > TERMINAL_TAIL_CHARS ? joined.slice(-TERMINAL_TAIL_CHARS) : joined;
  target.tailChunks = capped.length > 0 ? [capped] : [];
  target.tailHead = 0;
  target.tailChars = capped.length;
  return capped;
}

function tailSuffix(target: Entry, maxChars: number): string {
  const count = target.tailChunks.length - target.tailHead;
  if (count <= 0) return "";
  if (count === 1) {
    const only = target.tailChunks[target.tailHead] as string;
    return only.length > maxChars ? only.slice(-maxChars) : only;
  }
  const parts: string[] = [];
  let need = maxChars;
  for (let i = target.tailChunks.length - 1; i >= target.tailHead && need > 0; i -= 1) {
    const chunk = target.tailChunks[i] as string;
    if (chunk.length >= need) {
      parts.push(chunk.slice(-need));
      need = 0;
    } else if (chunk.length > 0) {
      parts.push(chunk);
      need -= chunk.length;
    }
  }
  parts.reverse();
  return parts.join("");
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

  function evictOneBeforeInsert(): void {
    while (entries.size >= MAX_TERMINAL_RUNTIME_ENTRIES) {
      let victimKey: string | undefined;
      for (const [k, candidate] of entries) {
        if (candidate.runtime.status !== "running") {
          victimKey = k;
          break;
        }
      }
      if (victimKey === undefined) {
        victimKey = entries.keys().next().value;
      }
      if (victimKey === undefined) break;
      const victim = entries.get(victimKey);
      if (victim) clearTimeout(victim.quietTimer);
      entries.delete(victimKey);
    }
  }

  function entry(threadId: string, terminalId: string): Entry {
    const key = keyOf(threadId, terminalId);
    let found = entries.get(key);
    if (!found) {
      // Evict before inserting so a brand-new "starting" entry can never self-evict when all slots are "running".
      if (entries.size >= MAX_TERMINAL_RUNTIME_ENTRIES) evictOneBeforeInsert();
      found = {
        runtime: { ...EMPTY_TERMINAL_RUNTIME, manualTitle: titles()[key] ?? null },
        scanner: createOscScanner(),
        tailChunks: [],
        tailHead: 0,
        tailChars: 0,
        lastOutputAt: null,
        commandStartedAt: null,
        gate: NEEDS_YOU_INITIAL,
        quietTimer: undefined,
      };
      entries.set(key, found);
    } else {
      entries.delete(key);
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

  function lastLine(target: Entry): string {
    const lines = stripAnsi(tailSuffix(target, 1024)).split("\n");
    return lines[lines.length - 1] ?? "";
  }

  function armQuietCheck(threadId: string, terminalId: string, target: Entry) {
    clearTimeout(target.quietTimer);
    target.quietTimer = setTimeout(() => {
      target.quietTimer = undefined;
      if (target.runtime.status !== "running") return;
      const quietMs = deps.now() - (target.lastOutputAt ?? target.runtime.lastActivityAt ?? deps.now());
      if (signal(threadId, terminalId, target, { kind: "quiet_prompt", quietMs, lastLine: lastLine(target) }, false)) emit();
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
        clearTail(target);
        // An older prompt check must not fire against replayed history.
        clearTimeout(target.quietTimer);
        target.quietTimer = undefined;
      }
      appendTail(target, data);
      const now = deps.now();
      if (!replay) target.lastOutputAt = now;
      // A replay is old output: the idle clock starts when this window first sees the terminal, not at each reattach.
      // Live chunks coalesce lastActivityAt updates to at most once per TERMINAL_ACTIVITY_EMIT_INTERVAL_MS so
      // 100-500Hz PTY bursts do not re-render every subscriber on every chunk.
      const prevActivity = target.runtime.lastActivityAt;
      const lastActivityAt = replay
        ? (prevActivity ?? now)
        : prevActivity === null || now - prevActivity >= TERMINAL_ACTIVITY_EMIT_INTERVAL_MS
          ? now
          : prevActivity;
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
      const found = entries.get(keyOf(threadId, terminalId));
      return found ? materializeTail(found) : "";
    },
    /** Reclaims output tails of exited/error terminals (or all tails under severe memory pressure). */
    reclaimIdleTails(aggressive = false): number {
      let reclaimed = 0;
      for (const target of entries.values()) {
        if (target.tailChars === 0) continue;
        if (!aggressive && target.runtime.status === "running") continue;
        clearTail(target);
        reclaimed += 1;
      }
      return reclaimed;
    },
    /** Number of terminal runtime entries currently retained (for diagnostics & tests). */
    size(): number {
      return entries.size;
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

registerIdleReclaimer((pass) => {
  terminalRuntime.reclaimIdleTails(pass.reason === "memory-watchdog");
});
