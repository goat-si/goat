import { describe, expect, it } from "@effect/vitest";
import type { LogLine } from "@goat2/contracts-rs";
import {
  applyThreadEvent,
  emptyThreadState,
  hasVisibleTimelineContent,
  projectGoat2Thread,
} from "./threadProjection.ts";

describe("session.cleared projection", () => {
  it("projects user_clear and bot_session_reset as deterministic system_notice items", () => {
    let state = emptyThreadState("t-1");
    const userClear: LogLine = {
      v: 4,
      seq: 2,
      at: "2026-12-11T00:01:00Z",
      type: "session.cleared",
      reason: "user_clear",
    };
    const botReset: LogLine = {
      v: 4,
      seq: 5,
      at: "2026-12-11T00:02:00Z",
      type: "session.cleared",
      reason: "bot_session_reset",
    };
    state = applyThreadEvent(state, { type: "thread_event", subId: "s-1", threadId: "t-1", line: userClear });
    expect(hasVisibleTimelineContent(state)).toBe(true);
    state = applyThreadEvent(state, { type: "thread_event", subId: "s-1", threadId: "t-1", line: botReset });

    const projection = projectGoat2Thread(state);
    const notices = projection.turnItems.filter((item) => item.type === "system_notice");
    expect(notices.map((n) => ({ id: n.id, message: n.message }))).toEqual([
      { id: "session_cleared:user_clear:2", message: "Context cleared" },
      { id: "session_cleared:bot_session_reset:5", message: "Bot session reset" },
    ]);
  });
});
