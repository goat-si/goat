import {
  ComputerUseHistoryError,
  ComputerUseHistoryInput,
  ComputerUseHistoryResult,
  type ComputerUseHistoryCursor,
  type ComputerUseHistoryEntry,
} from "@goat/contracts";
import type {
  LogLine,
  ScreenCallMeta,
  ScreenRunMeta,
  ScreenTargetLabel,
  TurnItem,
} from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { wireThread } from "./remoteThreadIdentity.ts";
import { getGoat2ThreadSeq, type Goat2Wire } from "./threadRegistry.ts";
import { Goat2ReadError, Goat2WireClosedError, Goat2WireError } from "./wire.ts";

type HistoryEntry = typeof ComputerUseHistoryEntry.Type;
type HistoryCursor = typeof ComputerUseHistoryCursor.Type;
type HistoryResult = typeof ComputerUseHistoryResult.Type;

const decodeHistoryInput = Schema.decodeUnknownSync(ComputerUseHistoryInput);
const decodeHistoryResult = Schema.decodeUnknownSync(ComputerUseHistoryResult);

const DEFAULT_HISTORY_LIMIT = 30;
const MAX_HISTORY_LIMIT = 100;
const PAGE_SCAN_LIMIT = 200;
const MAX_PAGES_PER_CALL = 5;
const MAX_SAFE_WIRE_SEQ = Number.MAX_SAFE_INTEGER;

const COMPUTER_USE_OR_BROWSER_TOOL_RE =
  /(?:^|[.:/_-])(?:screen[._]run|cua[._-]|computer[._-]?use|preview[._-]|browser[._-])/iu;

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function nonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function parseTimestampMs(raw: string | null | undefined): number {
  if (!raw) return 0;
  const parsed = Date.parse(raw);
  return Number.isFinite(parsed) ? Math.trunc(parsed) : 0;
}

function toSafePositiveId(seq: number, slot: number): number {
  const safeSeq = Math.max(1, Math.floor(seq));
  const safeSlot = Math.max(0, Math.min(999, Math.floor(slot)));
  const candidate = safeSeq * 1000 + safeSlot + 1;
  return Number.isSafeInteger(candidate) && candidate >= 1 ? candidate : Math.max(1, safeSeq);
}

function mapScreenRunVerdict(status: string | undefined): "sent" | "refused" | "unknown_outcome" {
  switch (status?.trim().toLowerCase()) {
    case "ok":
    case "sent":
    case "completed":
      return "sent";
    case "unknown":
    case "unknown_outcome":
    case "timed_out":
      return "unknown_outcome";
    default:
      return "refused";
  }
}

function targetFieldsFromLabel(
  subject: ScreenTargetLabel | undefined,
): Pick<HistoryEntry, "targetKind" | "appId" | "appName" | "tabHost"> {
  if (!subject) {
    return { targetKind: "app", appId: null, appName: null, tabHost: null };
  }
  const kind = subject.kind.trim().toLowerCase();
  if (kind === "tab" || kind === "browser" || kind === "site") {
    return {
      targetKind: "tab",
      appId: null,
      appName: null,
      tabHost: nonEmptyString(subject.label),
    };
  }
  return {
    targetKind: "app",
    appId: nonEmptyString(subject.bundleId),
    appName: nonEmptyString(subject.label),
    tabHost: null,
  };
}

function extractScreenRunMeta(output: unknown): ScreenRunMeta | undefined {
  const rec = asRecord(output);
  if (!rec) return undefined;
  const nested = asRecord(rec.screenRun);
  if (nested) return nested as unknown as ScreenRunMeta;
  const structured = asRecord(rec.structuredContent);
  const structuredRun = asRecord(structured?.screenRun);
  if (structuredRun) return structuredRun as unknown as ScreenRunMeta;
  return undefined;
}

function entriesFromScreenCell(
  threadId: string,
  seq: number,
  recordedAt: number,
  item: Extract<TurnItem, { type: "screen_cell"; cellStatus: unknown }>,
): ReadonlyArray<HistoryEntry> {
  const isBrowser = item.engine !== undefined;
  const verdict = mapScreenRunVerdict(item.cellStatus);
  const refusalCode = verdict === "sent" ? null : item.cellStatus;
  return [
    {
      id: toSafePositiveId(seq, 0),
      threadId,
      recordedAt,
      orderSeq: seq,
      targetKind: isBrowser ? "tab" : "app",
      appId: null,
      appName: isBrowser ? null : nonEmptyString(item.title),
      tabHost: isBrowser ? nonEmptyString(item.title) : null,
      method: nonEmptyString(item.action) ?? "screen_run",
      targetLabel: nonEmptyString(item.title),
      verdict,
      refusalCode,
      typedLength: null,
      typedText: null,
    },
  ];
}

function entriesFromScreenRunMeta(
  threadId: string,
  seq: number,
  recordedAt: number,
  meta: ScreenRunMeta,
): ReadonlyArray<HistoryEntry> {
  const calls = Array.isArray(meta.calls) ? (meta.calls as ReadonlyArray<ScreenCallMeta>) : [];
  if (calls.length > 0) {
    const out: Array<HistoryEntry> = [];
    for (let i = calls.length - 1; i >= 0; i -= 1) {
      const call = calls[i];
      if (!call) continue;
      const target = targetFieldsFromLabel(call.subject ?? meta.targets?.[0]);
      const verdict = mapScreenRunVerdict(call.outcome);
      out.push({
        id: toSafePositiveId(seq, i),
        threadId,
        recordedAt,
        orderSeq: seq,
        ...target,
        method: nonEmptyString(call.method) ?? nonEmptyString(call.verb) ?? "screen_run",
        targetLabel: nonEmptyString(call.shortcut) ?? nonEmptyString(meta.title),
        verdict,
        refusalCode: verdict === "sent" ? null : (nonEmptyString(call.errorCode) ?? nonEmptyString(meta.errorCode)),
        typedLength: null,
        typedText: null,
      });
    }
    return out;
  }
  const target = targetFieldsFromLabel(meta.targets?.[0]);
  const verdict = mapScreenRunVerdict(meta.status ?? "completed");
  const method =
    nonEmptyString(meta.action) ??
    (Array.isArray(meta.steps) && meta.steps.length > 0 ? nonEmptyString(meta.steps[0]) : null) ??
    "screen_run";
  return [
    {
      id: toSafePositiveId(seq, 0),
      threadId,
      recordedAt,
      orderSeq: seq,
      ...target,
      method,
      targetLabel: nonEmptyString(meta.title),
      verdict,
      refusalCode: verdict === "sent" ? null : (nonEmptyString(meta.errorCode) ?? nonEmptyString(meta.status)),
      typedLength: null,
      typedText: null,
    },
  ];
}

function entriesFromDynamicTool(
  threadId: string,
  seq: number,
  recordedAt: number,
  item: Extract<TurnItem, { type: "dynamic_tool"; toolName: string | null }>,
): ReadonlyArray<HistoryEntry> {
  const screenRun = extractScreenRunMeta(item.output);
  if (screenRun !== undefined) {
    return entriesFromScreenRunMeta(threadId, seq, recordedAt, screenRun);
  }
  const toolName = nonEmptyString(item.toolName);
  if (toolName === null || !COMPUTER_USE_OR_BROWSER_TOOL_RE.test(toolName)) {
    return [];
  }
  const rawInput = asRecord(item.input);
  const isTab = /(?:preview|browser|tab)/iu.test(toolName);
  const verdict =
    item.status === "completed"
      ? "sent"
      : item.status === "failed" || item.status === "cancelled"
        ? "refused"
        : "unknown_outcome";
  return [
    {
      id: toSafePositiveId(seq, 0),
      threadId,
      recordedAt,
      orderSeq: seq,
      targetKind: isTab ? "tab" : "app",
      appId: isTab ? null : (nonEmptyString(rawInput?.bundleId) ?? nonEmptyString(rawInput?.appId)),
      appName: isTab ? null : (nonEmptyString(rawInput?.appName) ?? nonEmptyString(rawInput?.name)),
      tabHost: isTab ? nonEmptyString(rawInput?.host) : null,
      method: toolName,
      targetLabel: nonEmptyString(item.title),
      verdict,
      refusalCode: verdict === "sent" ? null : item.status,
      typedLength: null,
      typedText: null,
    },
  ];
}

function isScreenCellItem(
  item: TurnItem,
): item is Extract<TurnItem, { type: "screen_cell"; cellStatus: unknown }> {
  return item.type === "screen_cell" && "cellStatus" in item && "action" in item;
}

function isDynamicToolItem(
  item: TurnItem,
): item is Extract<TurnItem, { type: "dynamic_tool"; toolName: string | null }> {
  return item.type === "dynamic_tool" && "toolName" in item;
}

function projectLineToHistoryEntries(
  threadId: string,
  line: LogLine,
): ReadonlyArray<HistoryEntry> {
  if (line.type !== "item.completed") return [];
  const recordedAt = parseTimestampMs(line.item.completedAt ?? line.item.updatedAt ?? line.at);
  if (isScreenCellItem(line.item)) {
    return entriesFromScreenCell(threadId, line.seq, recordedAt, line.item);
  }
  if (isDynamicToolItem(line.item)) {
    return entriesFromDynamicTool(threadId, line.seq, recordedAt, line.item);
  }
  return [];
}

function mapHistoryError(error: unknown): ComputerUseHistoryError {
  if (error instanceof ComputerUseHistoryError) return error;
  if (
    error instanceof Goat2ReadError ||
    error instanceof Goat2WireError ||
    error instanceof Goat2WireClosedError
  ) {
    return new ComputerUseHistoryError({ message: error.message, cause: error });
  }
  return new ComputerUseHistoryError({
    message: error instanceof Error ? error.message : "Could not load computer use history.",
    cause: error,
  });
}

/**
 * Projects newest-first computer-use / screen-cell input history from a GOAT 2 thread's
 * persisted `read_page` event log (never exposing raw typed text or secrets).
 */
export function readGoat2ComputerUseHistory(
  wire: Goat2Wire,
  rawInput: unknown,
): Effect.Effect<HistoryResult, ComputerUseHistoryError> {
  return Effect.gen(function* () {
    const input = decodeHistoryInput(rawInput);
    const limit = Math.max(1, Math.min(MAX_HISTORY_LIMIT, input.limit ?? DEFAULT_HISTORY_LIMIT));
    const appliedSeq = getGoat2ThreadSeq(wire, input.threadId) ?? 0;
    let before =
      input.before !== undefined
        ? Math.max(1, Math.floor(input.before.orderSeq ?? input.before.id))
        : appliedSeq > 0
          ? appliedSeq + 1
          : MAX_SAFE_WIRE_SEQ;

    const target = wireThread(input.threadId, wire);
    const entries: Array<HistoryEntry> = [];
    let hasMorePages = false;
    let oldestLineSeq: number | null = null;
    let oldestLineRecordedAt = 0;

    for (let pageIndex = 0; pageIndex < MAX_PAGES_PER_CALL && before > 1; pageIndex += 1) {
      const frame = yield* wire.read({
        type: "read_page",
        ...target,
        before,
        limit: PAGE_SCAN_LIMIT,
      });
      if (frame.type !== "page") {
        return yield* Effect.fail(
          new ComputerUseHistoryError({
            message: `Expected page frame, received ${frame.type}.`,
          }),
        );
      }
      const lines = frame.lines;
      if (lines.length === 0) {
        hasMorePages = false;
        break;
      }
      const pageOldest = lines[0];
      if (!pageOldest) {
        hasMorePages = false;
        break;
      }
      for (let i = lines.length - 1; i >= 0; i -= 1) {
        const line = lines[i];
        if (!line) continue;
        const projected = projectLineToHistoryEntries(input.threadId, line);
        if (projected.length > 0) {
          entries.push(...projected);
        }
        oldestLineSeq = line.seq;
        oldestLineRecordedAt = parseTimestampMs(line.at);
        if (entries.length >= limit) {
          // Stop cleanly on a line boundary so nextCursor resumes strictly before this line.
          break;
        }
      }
      hasMorePages = frame.hasMore || (oldestLineSeq !== null && oldestLineSeq > pageOldest.seq);
      if (entries.length >= limit || !frame.hasMore || pageOldest.seq >= before) {
        break;
      }
      before = pageOldest.seq;
    }

    const pageEntries = entries.slice(0, limit);
    const lastEntry = pageEntries[pageEntries.length - 1];
    const cursorSeq = lastEntry?.orderSeq ?? oldestLineSeq;
    const nextCursor: HistoryCursor | null =
      hasMorePages && cursorSeq !== null && cursorSeq > 1
        ? {
            recordedAt: lastEntry?.recordedAt ?? oldestLineRecordedAt,
            orderSeq: cursorSeq,
            id: cursorSeq,
          }
        : null;

    return decodeHistoryResult({
      entries: pageEntries,
      nextCursor,
    });
  }).pipe(Effect.mapError(mapHistoryError));
}
