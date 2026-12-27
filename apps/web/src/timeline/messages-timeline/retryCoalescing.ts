import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import {
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
  resolveGoatMcpToolId,
} from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import {
  workEntryDisplayIndicatesToolFailure,
  workEntryIndicatesToolSuccess,
  type TimelineEntry,
  type WorkLogEntry,
} from "../../session-logic";
import type { MessagesTimelineRow } from "./types";

const NON_RETRYABLE_TOOL_ITEM_TYPES: ReadonlySet<WorkLogEntry["itemType"]> = new Set([
  "error",
  "system_notice",
  "notification",
  "todo_list",
  "reasoning",
  "approval_request",
  "user_input_request",
  "thread_created",
  "checkpoint",
  "subagent",
  "compaction",
]);

function normalizeGoatCallPath(input: unknown): string | null {
  const raw = goatCallTarget(input).path;
  if (typeof raw !== "string") return null;
  const path = raw.trim().toLowerCase();
  return path.length > 0 ? path : null;
}

function workEntryToolDataInput(entry: WorkLogEntry): unknown {
  const data = entry.toolData;
  if (data === null || typeof data !== "object" || Array.isArray(data)) return undefined;
  const record = data as Record<string, unknown>;
  return record.input ?? record.arguments ?? record.rawInput;
}

/**
 * Stable tool identity used to detect when a failed tool retry is superseded by a later successful
 * call to the same tool within the same turn, and to coalesce consecutive identical unresolved
 * tool failures. Returns `null` for non-tool entries and ambiguous calls so unrelated failures
 * are never suppressed or merged.
 */
function failedToolIdentityKey(entry: WorkLogEntry): string | null {
  if (
    entry.sourceActivityKind === "runtime.error" ||
    entry.sourceActivityKind === "context-compaction" ||
    entry.questionAnswer !== undefined ||
    entry.projectedItem?.item.type === "error" ||
    (entry.itemType !== undefined && NON_RETRYABLE_TOOL_ITEM_TYPES.has(entry.itemType))
  ) {
    return null;
  }

  const payload = entry.structuredPayload;
  if (payload !== undefined) {
    switch (payload.type) {
      case "dynamic_tool": {
        const resolved = resolveGoatMcpItemCall({
          toolName: payload.toolName,
          input: payload.input,
        });
        const shipped =
          resolveGoatMcpShippedToolId(resolved.toolName) ??
          resolveGoatMcpToolId(resolved.toolName);
        if (shipped === "goat_call") {
          const targetPath = normalizeGoatCallPath(payload.input);
          return targetPath ? `goat_call:${targetPath}` : null;
        }
        if (shipped) return `goat:${shipped}`;
        const rawName = (resolved.toolName ?? payload.toolName)?.trim().toLowerCase();
        return rawName ? `dynamic:${rawName}` : null;
      }
      case "command_execution": {
        const cmd = (payload.input || entry.command || "").trim();
        return cmd ? `cmd:${cmd}` : null;
      }
      case "file_change": {
        const paths = (
          payload.changes?.length ? payload.changes.map((c) => c.path) : [payload.fileName]
        )
          .map((p) => p.trim())
          .filter(Boolean)
          .toSorted();
        return paths.length > 0 ? `file:${paths.join("\0")}` : null;
      }
      case "file_search": {
        const query = (payload.pattern ?? entry.detail ?? "").trim();
        return query ? `file_search:${query}` : null;
      }
      case "web_search": {
        const query = (
          payload.patterns?.length ? payload.patterns.join("\0") : (entry.detail ?? "")
        ).trim();
        return query ? `web_search:${query}` : null;
      }
      default:
        return null;
    }
  }

  // Synthetic fallback when no structuredPayload is attached (e.g. legacy / unit fixtures).
  const candidateName = entry.toolTitle ?? entry.label;
  const input = workEntryToolDataInput(entry);
  const resolved = resolveGoatMcpItemCall({ toolName: candidateName, input });
  const shipped =
    resolveGoatMcpShippedToolId(resolved.toolName) ?? resolveGoatMcpToolId(resolved.toolName);
  if (shipped === "goat_call") {
    const targetPath = normalizeGoatCallPath(input);
    return targetPath ? `goat_call:${targetPath}` : null;
  }
  if (shipped) return `goat:${shipped}`;
  if (entry.command?.trim()) return `cmd:${entry.command.trim()}`;
  if (entry.toolTitle?.trim()) return `tool:${entry.toolTitle.trim().toLowerCase()}`;
  return null;
}

function isFailedEntryForRetryOrCoalesce(entry: WorkLogEntry): boolean {
  if (
    entry.toolLifecycleStatus === "declined" ||
    entry.toolLifecycleStatus === "inProgress" ||
    entry.toolLifecycleStatus === "stopped"
  ) {
    return false;
  }
  return (
    entry.tone === "error" ||
    entry.toolLifecycleStatus === "failed" ||
    workEntryDisplayIndicatesToolFailure(entry)
  );
}

/**
 * Returns entry IDs of failed tool calls that were superseded by a later successful call to the
 * same tool within the same `(turnSegment, runId, attemptId)`. Run this on unfiltered
 * `input.timelineEntries` so `toolCallVisibility: "hideSuccessful"` does not erase the later
 * success before superseded retries are identified.
 */
export function deriveSupersededFailedToolEntryIds(
  timelineEntries: ReadonlyArray<TimelineEntry>,
): ReadonlySet<string> {
  const buckets = new Map<string, Array<Extract<TimelineEntry, { kind: "work" }>>>();
  let turnSegment = 0;
  for (const entry of timelineEntries) {
    if (entry.kind === "message" && entry.message.role === "user") {
      turnSegment += 1;
      continue;
    }
    if (entry.kind !== "work") continue;
    const key = `${turnSegment}\0${entry.entry.runId ?? ""}\0${entry.attempt?.id ?? ""}`;
    const list = buckets.get(key);
    if (list) list.push(entry);
    else buckets.set(key, [entry]);
  }

  const superseded = new Set<string>();
  for (const entries of buckets.values()) {
    const succeededToolKeys = new Set<string>();
    for (let index = entries.length - 1; index >= 0; index -= 1) {
      const item = entries[index];
      if (!item) continue;
      const toolKey = failedToolIdentityKey(item.entry);
      if (toolKey === null) continue;
      if (workEntryIndicatesToolSuccess(item.entry)) {
        succeededToolKeys.add(toolKey);
      } else if (isFailedEntryForRetryOrCoalesce(item.entry) && succeededToolKeys.has(toolKey)) {
        superseded.add(item.id);
      }
    }
  }
  return superseded;
}

/**
 * Coalescing key for standalone unresolved failed rows. Returns `null` for non-failed rows or
 * entries that cannot be safely identified as identical failures.
 */
function failedRowCoalesceKey(entry: WorkLogEntry): string | null {
  if (
    !isFailedEntryForRetryOrCoalesce(entry) ||
    entry.sourceActivityKind === "context-compaction" ||
    entry.questionAnswer !== undefined ||
    entry.itemType === "system_notice" ||
    entry.itemType === "notification" ||
    entry.itemType === "todo_list"
  ) {
    return null;
  }

  const projectedItem = entry.projectedItem?.item;
  if (projectedItem?.type === "error" || entry.itemType === "error") {
    const failure = projectedItem?.type === "error" ? projectedItem.failure : undefined;
    if (failure) {
      return [
        "error",
        failure.class,
        failure.code ?? "",
        entry.label.trim(),
        failure.message.trim(),
        failure.resetAt ?? "",
        failure.log ?? "",
      ].join("\0");
    }
    return ["error", entry.label.trim(), (entry.detail ?? "").trim()].join("\0");
  }

  const toolKey = failedToolIdentityKey(entry);
  return toolKey === null ? null : `tool:${toolKey}`;
}

/**
 * Coalesces consecutive standalone unresolved failed `kind: "work"` rows that share the same
 * `(runId, attemptId, failedRowCoalesceKey)` into a single row anchored at the first row's `id`
 * with the latest entry's details and `repeatCount: N` (omitted when `N === 1`).
 */
export function coalesceConsecutiveFailedWorkRows(
  rows: ReadonlyArray<MessagesTimelineRow>,
  timelineEntryById: ReadonlyMap<string, TimelineEntry>,
): MessagesTimelineRow[] {
  const result: MessagesTimelineRow[] = [];
  let lastCoalesceSignature: string | null = null;

  for (const row of rows) {
    if (row.kind !== "work" || row.isExpandedToolGroup || row.groupedEntries.length !== 1) {
      result.push(row);
      lastCoalesceSignature = null;
      continue;
    }

    const entry = row.groupedEntries[0];
    if (entry === undefined) {
      result.push(row);
      lastCoalesceSignature = null;
      continue;
    }
    const key = failedRowCoalesceKey(entry);
    if (key === null) {
      result.push(row);
      lastCoalesceSignature = null;
      continue;
    }

    const attemptId = timelineEntryById.get(entry.id)?.attempt?.id ?? null;
    const signature = `${entry.runId ?? ""}\0${attemptId ?? ""}\0${key}`;
    const previous = result.at(-1);
    if (
      lastCoalesceSignature === signature &&
      previous?.kind === "work" &&
      !previous.isExpandedToolGroup
    ) {
      const { displayLabel: _prevDisplayLabel, ...previousRest } = previous;
      result[result.length - 1] = {
        ...previousRest,
        createdAt: row.createdAt,
        groupedEntries: [entry],
        ...(row.displayLabel === undefined ? {} : { displayLabel: row.displayLabel }),
        repeatCount: (previous.repeatCount ?? 1) + 1,
      };
      continue;
    }

    result.push(row);
    lastCoalesceSignature = signature;
  }

  return result;
}
