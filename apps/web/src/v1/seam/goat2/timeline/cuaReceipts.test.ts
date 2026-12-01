// Unit tests for concise single-line Computer Use approval receipts and Esc emergency-stop
// timeline history extraction (never rendering inline approval cards in chat).
import { describe, expect, it } from "vitest";
import { line } from "../../../../host/fakeHost.ts";
import { extractComputerUseHistoryEntries } from "./cuaReceipts.ts";
import { projectGoat2Lines } from "./projectThread.ts";

const TS_1 = "2026-12-01T14:00:00.000Z";
const TS_2 = "2026-12-01T14:01:00.000Z";
const TS_3 = "2026-12-01T14:02:00.000Z";
const TS_4 = "2026-12-01T14:03:00.000Z";

describe("Computer Use timeline receipts", () => {
  it("keeps open cua_ requests out of inline system_notice rows and emits concise receipts once resolved", () => {
    const openLines = [
      line(1, TS_1, {
        type: "request.opened",
        requestId: "cua_app_1",
        runId: "run-1",
        itemId: null,
        kind: "approval",
        summary: "Allow Scout to use Notes on your computer?",
        computerUseApp: { app: "Notes" },
      }),
    ];

    const projectedOpen = projectGoat2Lines("thread-1", openLines);
    expect(projectedOpen.visibleTurnItems.filter((entry) => entry.item.type === "system_notice")).toHaveLength(0);
    expect(extractComputerUseHistoryEntries(openLines)).toEqual([]);

    const resolvedLines = [
      ...openLines,
      line(2, TS_2, {
        type: "request.resolved",
        requestId: "cua_app_1",
        outcome: "acceptForSession",
      }),
      line(3, TS_3, {
        type: "request.opened",
        requestId: "cua_app_2",
        runId: "run-1",
        itemId: null,
        kind: "approval",
        summary: "Allow Scout to use Mail on your computer?",
        computerUseApp: { app: "Mail" },
      }),
      line(4, TS_4, {
        type: "request.resolved",
        requestId: "cua_app_2",
        outcome: "decline",
      }),
    ];

    const receipts = extractComputerUseHistoryEntries(resolvedLines);
    expect(receipts).toHaveLength(2);
    expect(receipts[0]).toMatchObject({
      kind: "approval_receipt",
      requestId: "cua_app_1",
      decision: "always_allowed",
      target: "Notes",
    });
    expect(receipts[1]).toMatchObject({
      kind: "approval_receipt",
      requestId: "cua_app_2",
      decision: "denied",
      target: "Mail",
    });
  });

  it("extracts Esc emergency stop history lines and avoids duplicate run_interrupt_result rows", () => {
    const lines = [
      line(1, TS_1, {
        type: "run.started",
        runId: "run-esc",
        inputIds: [],
        generation: 1,
        engineRef: null,
      }),
      line(2, TS_2, {
        type: "run.finished",
        runId: "run-esc",
        outcome: "interrupted",
        reason: "Stopped computer use (Esc)",
      }),
    ];

    const projected = projectGoat2Lines("thread-1", lines);
    expect(projected.visibleTurnItems.filter((entry) => entry.item.type === "run_interrupt_result")).toHaveLength(0);

    const history = extractComputerUseHistoryEntries(lines);
    expect(history).toHaveLength(1);
    expect(history[0]).toMatchObject({
      kind: "esc_stop",
      runId: "run-esc",
    });
  });
});
