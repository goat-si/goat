// "Needs you" for terminals (Part 7 MUX-3 §3.5): which terminal signals may raise attention, behind six gates so a
// chatty program never spams the person. Pure: the caller keeps one NeedsYouPaneState per terminal.
//
// 1. History replay: everything is dropped (and never counted).
// 2. Command done/failed: only after 15s or more of running.
// 3. Waiting for input: 3s quiet and the last line matches a conservative prompt list.
// 4. Focus: no escalation while the terminal is focused and the window visible; a per-terminal mute wins.
// 5. Cooldown 30s per terminal, and the same text not again within 60s.
// 6. Burst breaker: more than 5 qualifying signals within 2s mute the terminal for 60s.
// OSC 9;4 progress never reaches here (the scanner reports it apart).

import { assertNever } from "./exhaustive.ts";

export type NeedsYouSignal =
  | { readonly kind: "osc_notify"; readonly source: "osc9" | "osc777" | "osc99"; readonly title: string; readonly body: string }
  | { readonly kind: "command_done"; readonly durationMs: number; readonly exitCode: number | null }
  | { readonly kind: "quiet_prompt"; readonly quietMs: number; readonly lastLine: string };

export interface NeedsYouContext {
  readonly now: number;
  readonly isReplayingHistory: boolean;
  readonly focusedAndVisible: boolean;
  readonly muted: boolean;
}

export interface NeedsYouPaneState {
  readonly lastEscalatedAt: number | null;
  /** Escalated texts with their time, newest last (dedup window). */
  readonly recent: ReadonlyArray<{ readonly key: string; readonly at: number }>;
  /** Times of the latest qualifying signals (burst window). */
  readonly burst: ReadonlyArray<number>;
  readonly mutedUntil: number | null;
}

export type NeedsYouReason = "notify" | "command_done" | "command_failed" | "waiting_input";
export type NeedsYouDrop = "replay" | "below_threshold" | "not_prompt" | "burst_muted" | "muted" | "focused" | "cooldown" | "duplicate";

export type NeedsYouDecision =
  | { readonly escalate: true; readonly reason: NeedsYouReason; readonly text: string }
  | { readonly escalate: false; readonly drop: NeedsYouDrop };

export const NEEDS_YOU_INITIAL: NeedsYouPaneState = { lastEscalatedAt: null, recent: [], burst: [], mutedUntil: null };
export const NEEDS_YOU_COMMAND_MIN_MS = 15_000;
export const NEEDS_YOU_QUIET_MS = 3_000;
export const NEEDS_YOU_COOLDOWN_MS = 30_000;
export const NEEDS_YOU_DEDUP_MS = 60_000;
export const NEEDS_YOU_BURST_WINDOW_MS = 2_000;
export const NEEDS_YOU_BURST_LIMIT = 5;
export const NEEDS_YOU_BURST_MUTE_MS = 60_000;
const RECENT_LIMIT = 16;

const PROMPTS: ReadonlyArray<RegExp> = [
  /[[(](?:y\/n|yes\/no)[^\])]*[\])]\s*[?:]?$/i,
  /\(y\/n\)\??$/i,
  /\byes\/no\b[^?]*\?$/i,
  /\bpassword(?: for [^:]+)?:$/i,
  /\bpassphrase\b[^:]*:$/i,
  /\bpress (?:any key|enter|return)\b/i,
  /\b(?:continue|proceed|overwrite|replace|delete|remove)\?\s*(?:[[(][^\])]*[\])])?$/i,
];

/** The last printed line looks like a program waiting for the person (conservative list). */
export function isWaitingForInputLine(line: string): boolean {
  const trimmed = line.trim();
  if (trimmed.length === 0 || trimmed.length > 300) return false;
  return PROMPTS.some((pattern) => pattern.test(trimmed));
}

function qualify(signal: NeedsYouSignal): { readonly reason: NeedsYouReason; readonly text: string } | NeedsYouDrop {
  // parity:exhaustive NeedsYouSignal
  switch (signal.kind) {
    case "osc_notify": {
      const text = [signal.title.trim(), signal.body.trim()].filter(Boolean).join(": ");
      return { reason: "notify", text };
    }
    case "command_done":
      if (signal.durationMs < NEEDS_YOU_COMMAND_MIN_MS) return "below_threshold";
      return signal.exitCode !== null && signal.exitCode !== 0
        ? { reason: "command_failed", text: String(signal.exitCode) }
        : { reason: "command_done", text: "" };
    case "quiet_prompt":
      if (signal.quietMs < NEEDS_YOU_QUIET_MS || !isWaitingForInputLine(signal.lastLine)) return "not_prompt";
      return { reason: "waiting_input", text: signal.lastLine.trim() };
    default:
      return assertNever(signal, "needs-you signal");
  }
}

export function evaluateNeedsYou(state: NeedsYouPaneState, signal: NeedsYouSignal, context: NeedsYouContext): { readonly state: NeedsYouPaneState; readonly decision: NeedsYouDecision } {
  const drop = (next: NeedsYouPaneState, reason: NeedsYouDrop) => ({ state: next, decision: { escalate: false as const, drop: reason } });
  if (context.isReplayingHistory) return drop(state, "replay");
  const qualified = qualify(signal);
  if (typeof qualified === "string") return drop(state, qualified);

  const { now } = context;
  if (state.mutedUntil !== null && now < state.mutedUntil) return drop(state, "burst_muted");
  const burst = [...state.burst.filter((at) => now - at < NEEDS_YOU_BURST_WINDOW_MS), now].slice(-(NEEDS_YOU_BURST_LIMIT + 1));
  if (burst.length > NEEDS_YOU_BURST_LIMIT) return drop({ ...state, burst: [], mutedUntil: now + NEEDS_YOU_BURST_MUTE_MS }, "burst_muted");
  const counted: NeedsYouPaneState = { ...state, burst, mutedUntil: null };

  if (context.muted) return drop(counted, "muted");
  if (context.focusedAndVisible) return drop(counted, "focused");
  const key = qualified.reason + "\u0000" + qualified.text.replace(/\s+/g, " ").toLowerCase();
  const recent = counted.recent.filter((entry) => now - entry.at < NEEDS_YOU_DEDUP_MS);
  if (recent.some((entry) => entry.key === key)) return drop({ ...counted, recent }, "duplicate");
  if (counted.lastEscalatedAt !== null && now - counted.lastEscalatedAt < NEEDS_YOU_COOLDOWN_MS) return drop({ ...counted, recent }, "cooldown");
  return {
    state: { ...counted, lastEscalatedAt: now, recent: [...recent, { key, at: now }].slice(-RECENT_LIMIT) },
    decision: { escalate: true, reason: qualified.reason, text: qualified.text },
  };
}
