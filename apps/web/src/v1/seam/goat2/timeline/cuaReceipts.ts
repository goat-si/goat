// Extracts concise single-line Computer Use approval receipts and Esc emergency-stop
// history entries from a thread's log lines (zero inline approval cards in chat).
import type { LogLine, RequestOpened, RequestOutcome } from "../../../../host/wire.ts";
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
      readonly runId: string;
      readonly targetSummary: string | null;
      readonly at: string;
      readonly timestampLabel: string | null;
    };

const ESC_STOP_REASON_PATTERN =
  /stopped\s+computer\s+use\s*\(esc\)|computer\s+use\s+emergency\s+stop|esc\s+emergency\s+stop/i;
const ALLOW_TARGET_PATTERN =
  /^allow\s+.+?\s+to\s+(?:use|bring)\s+(.+?)(?:\s+on\s+your\s+computer|\s+in\s+your\s+browser|\s+to\s+the\s+front)?\??$/i;
const HUMAN_PAUSED_PATTERN = /paused,\s*you\s+used\s+the\s+screen/i;

export function isComputerUseTimelineRequest(request: Pick<RequestOpened, "requestId" | "computerUseApp">): boolean {
  return request.requestId.startsWith("cua_") || request.computerUseApp !== undefined;
}

export function isEscEmergencyStopReason(reason: string | null | undefined): boolean {
  if (typeof reason !== "string") return false;
  return ESC_STOP_REASON_PATTERN.test(reason.trim());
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
  if (HUMAN_PAUSED_PATTERN.test(firstLine)) return "Screen";
  const allowMatch = ALLOW_TARGET_PATTERN.exec(firstLine);
  if (allowMatch && allowMatch[1]) {
    const candidate = allowMatch[1].trim();
    if (candidate.length > 0) return candidate;
  }
  return firstLine.length > 0 ? firstLine : "Desktop";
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

export function extractComputerUseHistoryEntries(
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ComputerUseHistoryEntry> {
  const openedById = new Map<string, RequestOpened>();
  const entries: ComputerUseHistoryEntry[] = [];
  const seenResolved = new Set<string>();

  for (const line of lines) {
    if (line.type === "checkpoint") {
      for (const req of line.fold.openRequests) {
        if (isComputerUseTimelineRequest(req)) {
          openedById.set(req.requestId, req);
        }
      }
      continue;
    }
    if (line.type === "request.opened") {
      if (isComputerUseTimelineRequest(line)) {
        openedById.set(line.requestId, line);
      }
      continue;
    }
    if (line.type === "request.resolved") {
      const opened = openedById.get(line.requestId);
      if (!opened && !line.requestId.startsWith("cua_")) continue;
      if (seenResolved.has(line.requestId)) continue;
      seenResolved.add(line.requestId);
      entries.push({
        kind: "approval_receipt",
        id: `cua-receipt:${line.requestId}`,
        requestId: line.requestId,
        decision: mapOutcomeToReceiptDecision(line.outcome),
        target: opened ? extractTargetFromRequest(opened) : "Desktop",
        at: line.at,
        timestampLabel: formatReceiptTime(line.at),
      });
      continue;
    }
    if (line.type === "run.finished" && line.outcome === "interrupted" && isEscEmergencyStopReason(line.reason)) {
      entries.push({
        kind: "esc_stop",
        id: `cua-esc:${line.runId}:${line.seq}`,
        runId: line.runId,
        targetSummary: null,
        at: line.at,
        timestampLabel: formatReceiptTime(line.at),
      });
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
