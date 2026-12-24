// The host's own notice about an ordinary thread, such as a move to another machine that was not confirmed.
import { expect, it } from "vitest";
import { line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";

const notified = (seq: number, kind: "result" | "notice", text: string): LogLine =>
  line(seq, "2026-12-22T10:00:00.000Z", { type: "user.notified", runId: null, kind, text, source: "fixed" });

it("shows a notice on an ordinary thread as a warning line, and still hides a bot's reply kinds there", () => {
  const { undecodable, visibleTurnItems } = projectGoat2Thread({
    threadId: "t", lines: [notified(1, "result", "for a bot"), notified(2, "notice", "Mini did not confirm.")], streaming: {}, isBotThread: false,
  });
  expect(undecodable).toEqual([]);
  expect(visibleTurnItems.map((row) => row.item)).toEqual([
    expect.objectContaining({ type: "system_notice", message: "Mini did not confirm.", severity: "warning" }),
  ]);
});
