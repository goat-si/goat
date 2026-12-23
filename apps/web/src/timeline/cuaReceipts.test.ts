// Unit tests for concise single-line Computer Use approval receipts and Esc emergency-stop
// chronological timeline history projection and rendering (never inline approval cards or footer dumps).
import fs from "node:fs";
import path from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { item, line } from "../host/fakeHost.ts";
import { deriveMessagesTimelineRows } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import type { LogLine } from "../host/wire.ts";
import {
  createComputerUseHistoryTracker,
  cuaHistoryEntryAttachmentId,
  type ComputerUseHistoryEntry,
} from "./cuaReceipts.ts";

function extractComputerUseHistoryEntries(
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ComputerUseHistoryEntry> {
  const tracker = createComputerUseHistoryTracker();
  const entries: ComputerUseHistoryEntry[] = [];
  let activeRunId: string | null = null;
  for (const line of lines) {
    if (line.type === "checkpoint") {
      tracker.noteCheckpoint(line.fold.openRequests);
      if (line.fold.activeRunId !== null) activeRunId = line.fold.activeRunId;
    } else if (line.type === "run.started") {
      activeRunId = line.runId;
    } else if (line.type === "request.opened") {
      tracker.noteOpened(line);
    } else if (line.type === "request.resolved") {
      const entry = tracker.onResolved(line, activeRunId);
      if (entry) entries.push(entry);
    } else if (line.type === "run.finished") {
      const entry = tracker.onRunFinished(line);
      if (entry) entries.push(entry);
      if (activeRunId === line.runId) activeRunId = null;
    }
  }
  return entries;
}
import { projectGoat2Lines } from "./projectThread.ts";
import { renderComputerUseHistoryEntry } from "./V1ThreadTimeline.tsx";

const TS_1 = "2026-12-01T14:00:00.000Z";
const TS_2 = "2026-12-01T14:01:00.000Z";
const TS_3 = "2026-12-01T14:02:00.000Z";
const TS_4 = "2026-12-01T14:03:00.000Z";
const TS_5 = "2026-12-01T14:04:00.000Z";
const TS_6 = "2026-12-01T14:05:00.000Z";
const TS_7 = "2026-12-01T14:06:00.000Z";
const TS_8 = "2026-12-01T14:07:00.000Z";

function timelineRowsFor(lines: Parameters<typeof projectGoat2Lines>[1]) {
  const projected = projectGoat2Lines("thread-1", lines);
  expect(projected.undecodable).toEqual([]);
  const entries = deriveTimelineEntriesFromVisibleTurnItems({
    visibleTurnItems: projected.visibleTurnItems,
    optimisticMessages: [],
  });
  const rows = deriveMessagesTimelineRows({
    timelineEntries: entries,
    isWorking: false,
    turnDiffSummaries: [],
    supportsConversationRollback: false,
  });
  return { projected, entries, rows };
}

describe("Computer Use chronological timeline receipts", () => {
  it("suppresses open cua_ approvals from inline chat and emits concise receipts once resolved", () => {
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

    const openTimeline = timelineRowsFor(openLines);
    expect(openTimeline.projected.visibleTurnItems).toHaveLength(0);
    expect(openTimeline.projected.computerUseHistoryByAttachmentId.size).toBe(0);
    expect(openTimeline.rows).toHaveLength(0);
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

  it("places a resolved cua_ approval receipt chronologically between message 1 and message 2", () => {
    const lines = [
      line(1, TS_1, {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "followup",
        text: "Message 1: check Notes",
        clientRequestId: "c-1",
      }),
      line(2, TS_1, {
        type: "run.started",
        runId: "run-1",
        inputIds: ["in-1"],
        generation: 1,
        engineRef: null,
      }),
      line(3, TS_2, {
        type: "request.opened",
        requestId: "cua_app_notes",
        runId: "run-1",
        itemId: null,
        kind: "approval",
        summary: "Allow Scout to use Notes on your computer?",
        computerUseApp: { app: "Notes" },
      }),
      line(4, TS_3, {
        type: "request.resolved",
        requestId: "cua_app_notes",
        outcome: "accept",
      }),
      line(5, TS_4, {
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: item("thread-1", "run-1", "ans-1", TS_4, {
          type: "assistant_message",
          messageId: "msg-ans-1",
          text: "Checked Notes.",
          streaming: false,
        }),
      }),
      line(6, TS_4, {
        type: "run.finished",
        runId: "run-1",
        outcome: "completed",
      }),
      line(7, TS_5, {
        type: "input.accepted",
        inputId: "in-2",
        from: { kind: "user" },
        mode: "followup",
        text: "Message 2: follow up",
        clientRequestId: "c-2",
      }),
      line(8, TS_5, {
        type: "run.started",
        runId: "run-2",
        inputIds: ["in-2"],
        generation: 1,
        engineRef: null,
      }),
      line(9, TS_6, {
        type: "item.completed",
        runId: "run-2",
        engineLocator: null,
        item: item("thread-1", "run-2", "ans-2", TS_6, {
          type: "assistant_message",
          messageId: "msg-ans-2",
          text: "All done.",
          streaming: false,
        }),
      }),
      line(10, TS_6, {
        type: "run.finished",
        runId: "run-2",
        outcome: "completed",
      }),
    ];

    const { projected, rows } = timelineRowsFor(lines);
    const receiptAttachmentId = cuaHistoryEntryAttachmentId("cua-receipt:cua_app_notes");

    const msg1Index = rows.findIndex(
      (row) => row.kind === "message" && row.message.text === "Message 1: check Notes",
    );
    const receiptIndex = rows.findIndex(
      (row) => row.kind === "html-render" && row.htmlRender.attachmentId === receiptAttachmentId,
    );
    const msg2Index = rows.findIndex(
      (row) => row.kind === "message" && row.message.text === "Message 2: follow up",
    );

    expect(msg1Index).toBeGreaterThanOrEqual(0);
    expect(receiptIndex).toBeGreaterThan(msg1Index);
    expect(msg2Index).toBeGreaterThan(receiptIndex);

    const entry = projected.computerUseHistoryByAttachmentId.get(receiptAttachmentId);
    expect(entry).toMatchObject({
      kind: "approval_receipt",
      requestId: "cua_app_notes",
      decision: "allowed_once",
      target: "Notes",
    });
    if (!entry) throw new Error("expected approval receipt entry");

    const html = renderToStaticMarkup(
      renderComputerUseHistoryEntry(entry, { botName: "Scout", locale: "en" }),
    );
    expect(html).toContain("data-cua-approval-receipt");
    expect(html).toContain("Allowed Notes once · Scout");
  });

  it("renders host-emitted cua_esc_stop_* resolved records chronologically as ComputerUseEscStopHistoryLine", () => {
    const lines = [
      line(1, TS_1, {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "followup",
        text: "Message 1: open app",
        clientRequestId: "c-1",
      }),
      line(2, TS_1, {
        type: "run.started",
        runId: "run-esc",
        inputIds: ["in-1"],
        generation: 1,
        engineRef: null,
      }),
      line(3, TS_2, {
        type: "request.opened",
        requestId: "cua_esc_stop_1",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Stopped computer use (Esc)",
      }),
      line(4, TS_3, {
        type: "request.resolved",
        requestId: "cua_esc_stop_1",
        outcome: "withdrawn",
        text: "Stopped computer use (Esc)",
      }),
      // Same active run finishing with Esc stop reason should not produce a duplicate Esc history row.
      line(5, TS_4, {
        type: "run.finished",
        runId: "run-esc",
        outcome: "interrupted",
        reason: "Stopped computer use (Esc)",
      }),
      // Standalone host-emitted cua_esc_stop_* resolved record (no preceding request.opened).
      line(6, TS_5, {
        type: "request.resolved",
        requestId: "cua_esc_stop_2",
        outcome: "withdrawn",
        text: "Stopped computer use (Esc)",
      }),
      line(7, TS_6, {
        type: "input.accepted",
        inputId: "in-2",
        from: { kind: "user" },
        mode: "followup",
        text: "Message 2: continue",
        clientRequestId: "c-2",
      }),
      line(8, TS_7, {
        type: "run.started",
        runId: "run-next",
        inputIds: ["in-2"],
        generation: 1,
        engineRef: null,
      }),
      line(9, TS_8, {
        type: "run.finished",
        runId: "run-next",
        outcome: "completed",
      }),
    ];

    const { projected, rows } = timelineRowsFor(lines);
    const esc1AttachmentId = cuaHistoryEntryAttachmentId("cua-esc-req:cua_esc_stop_1");
    const esc2AttachmentId = cuaHistoryEntryAttachmentId("cua-esc-req:cua_esc_stop_2");

    // Zero duplicate run_interrupt_result rows.
    expect(
      projected.visibleTurnItems.filter((entry) => entry.item.type === "run_interrupt_result"),
    ).toHaveLength(0);
    // Exactly 2 Esc stop entries (the run.finished for run-esc deduplicated against cua_esc_stop_1).
    expect(projected.computerUseHistoryByAttachmentId.size).toBe(2);

    const msg1Index = rows.findIndex(
      (row) => row.kind === "message" && row.message.text === "Message 1: open app",
    );
    const esc1Index = rows.findIndex(
      (row) => row.kind === "html-render" && row.htmlRender.attachmentId === esc1AttachmentId,
    );
    const esc2Index = rows.findIndex(
      (row) => row.kind === "html-render" && row.htmlRender.attachmentId === esc2AttachmentId,
    );
    const msg2Index = rows.findIndex(
      (row) => row.kind === "message" && row.message.text === "Message 2: continue",
    );

    expect(msg1Index).toBeGreaterThanOrEqual(0);
    expect(esc1Index).toBeGreaterThan(msg1Index);
    expect(esc2Index).toBeGreaterThan(esc1Index);
    expect(msg2Index).toBeGreaterThan(esc2Index);

    const escEntry1 = projected.computerUseHistoryByAttachmentId.get(esc1AttachmentId);
    expect(escEntry1).toMatchObject({
      kind: "esc_stop",
      requestId: "cua_esc_stop_1",
      runId: null,
      targetSummary: null,
    });
    if (!escEntry1) throw new Error("expected escEntry1");
    const html1 = renderToStaticMarkup(
      renderComputerUseHistoryEntry(escEntry1, { botName: "Scout", locale: "en" }),
    );
    expect(html1).toContain("data-cua-esc-history-line");
    expect(html1).toContain("Stopped computer use");

    const escEntry2 = projected.computerUseHistoryByAttachmentId.get(esc2AttachmentId);
    expect(escEntry2).toMatchObject({
      kind: "esc_stop",
      requestId: "cua_esc_stop_2",
      runId: null,
      targetSummary: null,
    });
    if (!escEntry2) throw new Error("expected escEntry2");
    const html2 = renderToStaticMarkup(
      renderComputerUseHistoryEntry(escEntry2, { botName: "Scout", locale: "en" }),
    );
    expect(html2).toContain("data-cua-esc-history-line");
    expect(html2).toContain("Stopped computer use");
  });

  it("extracts Esc emergency stop history lines from interrupted runs chronologically without footer dumps", () => {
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
        reason: "Stopped computer use",
      }),
    ];

    const { projected, rows } = timelineRowsFor(lines);
    expect(
      projected.visibleTurnItems.filter((entry) => entry.item.type === "run_interrupt_result"),
    ).toHaveLength(0);

    const history = extractComputerUseHistoryEntries(lines);
    expect(history).toHaveLength(1);
    expect(history[0]).toMatchObject({
      kind: "esc_stop",
      runId: "run-esc",
    });

    const escAttachmentId = cuaHistoryEntryAttachmentId("cua-esc:run-esc:2");
    expect(
      rows.some(
        (row) => row.kind === "html-render" && row.htmlRender.attachmentId === escAttachmentId,
      ),
    ).toBe(true);

    const timelineSource = fs.readFileSync(
      path.resolve(import.meta.dirname, "V1ThreadTimeline.tsx"),
      "utf8",
    );
    expect(timelineSource).not.toContain("data-cua-timeline-receipts");
  });

  it("renders a Resume button on Esc stop history entries when onResume is wired", () => {
    const entry = {
      kind: "esc_stop" as const,
      id: "cua-esc-req:cua_esc_stop_1",
      runId: null,
      requestId: "cua_esc_stop_1",
      targetSummary: "Notes",
      at: TS_1,
      timestampLabel: "14:00",
    };

    const withoutResume = renderToStaticMarkup(
      renderComputerUseHistoryEntry(entry, { botName: "Scout", locale: "en" }),
    );
    expect(withoutResume).toContain("data-cua-esc-history-line");
    expect(withoutResume).not.toContain("data-cua-esc-history-resume");

    const withResume = renderToStaticMarkup(
      renderComputerUseHistoryEntry(entry, {
        botName: "Scout",
        locale: "en",
        onResume: () => {},
        resuming: false,
      }),
    );
    expect(withResume).toContain("data-cua-esc-history-resume");
    expect(withResume).toContain("Resume");
  });
});

describe("Computer Use receipt targets in another language", () => {
  it("names an unknown target from the ko catalog", async () => {
    setWebLocaleForTest("ko");
    try {
      await loadWebLocale("ko");
      const receipts = extractComputerUseHistoryEntries([
        line(1, TS_1, { type: "request.resolved", requestId: "cua_unknown_1", outcome: "accept" }),
      ]);
      expect(receipts[0]).toMatchObject({ kind: "approval_receipt", target: "데스크톱" });
    } finally {
      setWebLocaleForTest(null);
    }
  });
});
