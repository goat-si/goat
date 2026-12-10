import { describe, expect, it } from "vitest";
import {
  evaluateNeedsYou,
  isWaitingForInputLine,
  NEEDS_YOU_INITIAL,
  type NeedsYouContext,
  type NeedsYouPaneState,
  type NeedsYouSignal,
} from "./terminalNeedsYou.ts";

const ctx = (now: number, extra: Partial<NeedsYouContext> = {}): NeedsYouContext => ({ now, isReplayingHistory: false, focusedAndVisible: false, muted: false, ...extra });
const notify = (body: string): NeedsYouSignal => ({ kind: "osc_notify", source: "osc9", title: "", body });

function run(signals: ReadonlyArray<[NeedsYouSignal, NeedsYouContext]>, state: NeedsYouPaneState = NEEDS_YOU_INITIAL) {
  const decisions = [];
  for (const [signal, context] of signals) {
    const step = evaluateNeedsYou(state, signal, context);
    state = step.state;
    decisions.push(step.decision);
  }
  return { state, decisions };
}

describe("evaluateNeedsYou gates", () => {
  it("escalates an OSC notification with its text", () => {
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, notify("Build done"), ctx(0)).decision).toEqual({ escalate: true, reason: "notify", text: "Build done" });
  });

  it("gate 1: drops every signal while history replays, and replay never feeds the burst breaker", () => {
    const replay = Array.from({ length: 10 }, (_, i) => [notify("n" + i), ctx(i, { isReplayingHistory: true })] as [NeedsYouSignal, NeedsYouContext]);
    const { state, decisions } = run(replay);
    expect(decisions.every((d) => !d.escalate && d.drop === "replay")).toBe(true);
    expect(evaluateNeedsYou(state, notify("live"), ctx(20)).decision.escalate).toBe(true);
  });

  it("gate 2: a command counts once it ran 15s or more; a failure says so", () => {
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "command_done", durationMs: 14_999, exitCode: 0 }, ctx(0)).decision).toEqual({ escalate: false, drop: "below_threshold" });
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "command_done", durationMs: 15_000, exitCode: 0 }, ctx(0)).decision).toEqual({ escalate: true, reason: "command_done", text: "" });
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "command_done", durationMs: 60_000, exitCode: 2 }, ctx(0)).decision).toEqual({ escalate: true, reason: "command_failed", text: "2" });
  });

  it("gate 3: waiting for input needs 3s quiet and a whitelisted prompt", () => {
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "quiet_prompt", quietMs: 2_999, lastLine: "Continue? [y/N]" }, ctx(0)).decision).toEqual({ escalate: false, drop: "not_prompt" });
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "quiet_prompt", quietMs: 3_000, lastLine: "user@box:~$ " }, ctx(0)).decision).toEqual({ escalate: false, drop: "not_prompt" });
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, { kind: "quiet_prompt", quietMs: 3_000, lastLine: "Continue? [y/N] " }, ctx(0)).decision).toEqual({ escalate: true, reason: "waiting_input", text: "Continue? [y/N]" });
  });

  it("gate 4: no escalation while the pane is focused and the window visible, and per-terminal mute wins", () => {
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, notify("x"), ctx(0, { focusedAndVisible: true })).decision).toEqual({ escalate: false, drop: "focused" });
    expect(evaluateNeedsYou(NEEDS_YOU_INITIAL, notify("x"), ctx(0, { muted: true })).decision).toEqual({ escalate: false, drop: "muted" });
  });

  it("gate 5: one escalation per pane per 30s, and the same text not again within 60s", () => {
    const { decisions } = run([
      [notify("a"), ctx(0)],
      [notify("b"), ctx(29_999)],
      [notify("b"), ctx(30_000)],
      [notify("a"), ctx(59_999)],
      [notify("a"), ctx(61_000)],
    ]);
    expect(decisions.map((d) => (d.escalate ? "yes" : d.drop))).toEqual(["yes", "cooldown", "yes", "duplicate", "yes"]);
  });

  it("gate 6: more than 5 signals in 2s trip the breaker and mute the pane for 60s", () => {
    const burst = Array.from({ length: 6 }, (_, i) => [notify("s" + i), ctx(i * 100)] as [NeedsYouSignal, NeedsYouContext]);
    const { state, decisions } = run(burst);
    expect(decisions[5]).toEqual({ escalate: false, drop: "burst_muted" });
    expect(state.mutedUntil).toBe(500 + 60_000);
    expect(evaluateNeedsYou(state, notify("later"), ctx(60_499)).decision).toEqual({ escalate: false, drop: "burst_muted" });
    expect(evaluateNeedsYou(state, notify("later"), ctx(60_500)).decision.escalate).toBe(true);
  });

  it("never grows its memory without bound", () => {
    let state = NEEDS_YOU_INITIAL;
    for (let i = 0; i < 500; i += 1) state = evaluateNeedsYou(state, notify("n" + i), ctx(i * 61_000)).state;
    expect(state.recent.length).toBeLessThanOrEqual(16);
    expect(state.burst.length).toBeLessThanOrEqual(6);
  });
});

describe("isWaitingForInputLine", () => {
  it("accepts confirmation, password and press-key prompts only", () => {
    for (const line of ["Proceed (y/n)?", "Overwrite? [Y/n]", "Are you sure you want to continue connecting (yes/no/[fingerprint])?", "[sudo] password for me:", "Enter passphrase for key '/k':", "Press any key to continue", "Press ENTER to continue"]) {
      expect(isWaitingForInputLine(line)).toBe(true);
    }
    for (const line of ["", "$ ", "Downloading 40%", "error: y/n is not a command", "Password changed."]) {
      expect(isWaitingForInputLine(line)).toBe(false);
    }
  });
});
