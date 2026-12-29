import { describe, expect, it } from "vitest";
import {
  evaluateNeedsYou,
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
  it("gate 1: drops every signal while history replays, and replay never feeds the burst breaker", () => {
    const replay = Array.from({ length: 10 }, (_, i) => [notify("n" + i), ctx(i, { isReplayingHistory: true })] as [NeedsYouSignal, NeedsYouContext]);
    const { state, decisions } = run(replay);
    expect(decisions.every((d) => !d.escalate && d.drop === "replay")).toBe(true);
    expect(evaluateNeedsYou(state, notify("live"), ctx(20)).decision.escalate).toBe(true);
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
