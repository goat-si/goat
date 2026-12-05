// Extracts concise single-line Computer Use approval receipts and Esc emergency-stop
// history entries from a thread's log lines (zero inline approval cards in chat).
import type { LogLine, RequestOpened, RequestOutcome } from "../../../../host/wire.ts";
import { webT } from "../../../../i18n/index.ts";
import type { ComputerUseReceiptDecision } from "../cua/cuaCopy.ts";

export type ComputerUseHistoryEntry =
  | {
      readonly kind: "approval_receipt";
      readonly id: string;
      readonly requestId: string;
      readonly decision: ComputerUseReceiptDecision;
      readonly target: string;
      readonly at: string;
      readonly timestampLabel: string | null;
    }
  | {
      readonly kind: "esc_stop";
      readonly id: string;
      readonly runId: string | null;
      readonly requestId?: string | null;
      readonly targetSummary: string | null;
      readonly at: string;
      readonly timestampLabel: string | null;
    };

export const CUA_HISTORY_ATTACHMENT_PREFIX = "cua-history:";

const ESC_STOP_REASON_PATTERN =
  /stopped\s+computer\s+use\s*\(esc\)|computer\s+use\s+emergency\s+stop|esc\s+emergency\s+stop/i;
const ALLOW_TARGET_PATTERN =
  /^allow\s+.+?\s+to\s+(?:use|bring)\s+(.+?)(?:\s+on\s+your\s+computer|\s+in\s+your\s+browser|\s+to\s+the\s+front)?\??$/i;
const HUMAN_PAUSED_PATTERN = /paused,\s*you\s+used\s+the\s+screen/i;

export function isComputerUseEscStopRequestId(requestId: string): boolean {
  return (
    requestId === "cua_esc_stop" ||
    requestId.startsWith("cua_esc_stop_") ||
    requestId.startsWith("cua_esc_stop:")
  );
}

export function isComputerUseTimelineRequest(
  request: Pick<RequestOpened, "requestId" | "computerUseApp">,
): boolean {
  return request.requestId.startsWith("cua_") || request.computerUseApp !== undefined;
}

export function isEscEmergencyStopReason(reason: string | null | undefined): boolean {
  if (typeof reason !== "string") return false;
  return ESC_STOP_REASON_PATTERN.test(reason.trim());
}

export function cuaHistoryEntryAttachmentId(entryId: string): string {
  const full = `${CUA_HISTORY_ATTACHMENT_PREFIX}${entryId}`;
  return full.length <= 256 ? full : full.slice(0, 256);
}

export function isComputerUseHistoryAttachmentId(attachmentId: string): boolean {
  return attachmentId.startsWith(CUA_HISTORY_ATTACHMENT_PREFIX);
}

export function cuaHistoryEntryTitle(entry: ComputerUseHistoryEntry): string {
  if (entry.kind === "esc_stop") {
    return entry.targetSummary && entry.targetSummary.trim().length > 0
      ? `Stopped computer use (Esc) · ${entry.targetSummary.trim()}`
      : "Stopped computer use (Esc)";
  }
  switch (entry.decision) {
    case "allowed_once":
      return `Allowed ${entry.target} once`;
    case "always_allowed":
      return `Always allowed ${entry.target}`;
    case "denied":
      return `Denied ${entry.target}`;
    case "cancelled":
      return `Dismissed ${entry.target} request`;
  }
}

export function mapOutcomeToReceiptDecision(outcome: RequestOutcome): ComputerUseReceiptDecision {
  switch (outcome) {
    case "accept":
      return "allowed_once";
    case "acceptForSession":
    case "acceptAlways":
      return "always_allowed";
    case "decline":
      return "denied";
    default:
      return "cancelled";
  }
}

function extractTargetFromRequest(request: RequestOpened): string {
  const explicitApp = request.computerUseApp?.app?.trim();
  if (explicitApp) return explicitApp;
  const firstLine = (request.summary.split("\n")[0] ?? "").trim();
  if (HUMAN_PAUSED_PATTERN.test(firstLine)) return webT("cua.target.screen");
  const allowMatch = ALLOW_TARGET_PATTERN.exec(firstLine);
  if (allowMatch && allowMatch[1]) {
    const candidate = allowMatch[1].trim();
    if (candidate.length > 0) return candidate;
  }
  return firstLine.length > 0 ? firstLine : webT("cua.target.desktop");
}

function extractEscStopTargetSummary(request: RequestOpened | undefined): string | null {
  if (!request) return null;
  const explicitApp = request.computerUseApp?.app?.trim();
  if (explicitApp) return explicitApp;
  const firstLine = (request.summary.split("\n")[0] ?? "").trim();
  if (firstLine.length === 0) return null;
  const middotIndex = firstLine.indexOf("·");
  if (middotIndex >= 0) {
    const suffix = firstLine.slice(middotIndex + 1).trim();
    if (suffix.length > 0 && !isEscEmergencyStopReason(suffix)) {
      return suffix;
    }
  }
  if (isEscEmergencyStopReason(firstLine)) return null;
  return firstLine;
}

function formatReceiptTime(at: string): string | null {
  const parsed = Date.parse(at);
  if (!Number.isFinite(parsed)) return null;
  try {
    return new Date(parsed).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return null;
  }
}

export interface ComputerUseHistoryTracker {
  noteCheckpoint(openRequests: ReadonlyArray<RequestOpened>): void;
  noteOpened(request: RequestOpened): void;
  onResolved(
    line: Extract<LogLine, { type: "request.resolved" }>,
    activeRunId?: string | null,
  ): ComputerUseHistoryEntry | null;
  onRunFinished(line: Extract<LogLine, { type: "run.finished" }>): ComputerUseHistoryEntry | null;
}

export function createComputerUseHistoryTracker(): ComputerUseHistoryTracker {
  const openedById = new Map<string, RequestOpened>();
  const seenResolved = new Set<string>();
  const escStopRunIds = new Set<string>();

  return {
    noteCheckpoint(openRequests) {
      for (const req of openRequests) {
        if (isComputerUseTimelineRequest(req)) {
          openedById.set(req.requestId, req);
        }
      }
    },
    noteOpened(request) {
      if (isComputerUseTimelineRequest(request)) {
        openedById.set(request.requestId, request);
      }
    },
    onResolved(line, activeRunId = null) {
      const opened = openedById.get(line.requestId);
      if (!opened && !line.requestId.startsWith("cua_")) return null;
      if (seenResolved.has(line.requestId)) return null;
      seenResolved.add(line.requestId);
      if (
        isComputerUseEscStopRequestId(line.requestId) ||
        (opened !== undefined && isEscEmergencyStopReason(opened.summary))
      ) {
        const effectiveRunId = opened?.runId ?? activeRunId ?? null;
        if (effectiveRunId) {
          escStopRunIds.add(effectiveRunId);
        }
        return {
          kind: "esc_stop",
          id: `cua-esc-req:${line.requestId}`,
          runId: opened?.runId ?? null,
          requestId: line.requestId,
          targetSummary: extractEscStopTargetSummary(opened),
          at: line.at,
          timestampLabel: formatReceiptTime(line.at),
        };
      }
      return {
        kind: "approval_receipt",
        id: `cua-receipt:${line.requestId}`,
        requestId: line.requestId,
        decision: mapOutcomeToReceiptDecision(line.outcome),
        target: opened ? extractTargetFromRequest(opened) : webT("cua.target.desktop"),
        at: line.at,
        timestampLabel: formatReceiptTime(line.at),
      };
    },
    onRunFinished(line) {
      if (line.outcome !== "interrupted" || !isEscEmergencyStopReason(line.reason)) {
        return null;
      }
      if (escStopRunIds.has(line.runId)) {
        return null;
      }
      escStopRunIds.add(line.runId);
      return {
        kind: "esc_stop",
        id: `cua-esc:${line.runId}:${line.seq}`,
        runId: line.runId,
        requestId: null,
        targetSummary: null,
        at: line.at,
        timestampLabel: formatReceiptTime(line.at),
      };
    },
  };
}

export function extractComputerUseHistoryEntries(
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ComputerUseHistoryEntry> {
  const tracker = createComputerUseHistoryTracker();
  const entries: ComputerUseHistoryEntry[] = [];
  let activeRunId: string | null = null;

  for (const line of lines) {
    if (line.type === "checkpoint") {
      tracker.noteCheckpoint(line.fold.openRequests);
      if (line.fold.activeRunId !== null) activeRunId = line.fold.activeRunId;
      continue;
    }
    if (line.type === "run.started") {
      activeRunId = line.runId;
      continue;
    }
    if (line.type === "request.opened") {
      tracker.noteOpened(line);
      continue;
    }
    if (line.type === "request.resolved") {
      const entry = tracker.onResolved(line, activeRunId);
      if (entry) entries.push(entry);
      continue;
    }
    if (line.type === "run.finished") {
      const entry = tracker.onRunFinished(line);
      if (entry) entries.push(entry);
      if (activeRunId === line.runId) activeRunId = null;
    }
  }

  return entries;
}

const historyCache = new WeakMap<ReadonlyArray<LogLine>, ReadonlyArray<ComputerUseHistoryEntry>>();

export function cachedComputerUseHistoryEntries(
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ComputerUseHistoryEntry> {
  const hit = historyCache.get(lines);
  if (hit) return hit;
  const computed = extractComputerUseHistoryEntries(lines);
  historyCache.set(lines, computed);
  return computed;
}
