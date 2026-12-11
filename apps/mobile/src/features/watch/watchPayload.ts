import type { AgentActivityPhase } from "../../widgets/AgentActivity";

/** Maximum UTF-8 byte length allowed for WCSession `updateApplicationContext`. */
export const WATCH_CONTEXT_MAX_BYTES = 4096;
const MAX_WATCH_ITEMS = 8;

export interface WatchActivityItem {
  readonly environmentId: string;
  readonly threadId: string;
  readonly title: string;
  readonly project: string;
  readonly phase: AgentActivityPhase;
  readonly status: string;
  readonly approvalId?: string;
  readonly actionToken?: string;
}

export interface WatchSnapshotInput {
  readonly updatedAtMs: number;
  readonly activeCount: number;
  readonly pendingApprovalCount: number;
  readonly items: ReadonlyArray<WatchActivityItem>;
}

export interface WatchApplicationContextV1 {
  readonly v: 1;
  readonly updatedAtMs: number;
  readonly activeCount: number;
  readonly pendingApprovalCount: number;
  readonly truncated: boolean;
  readonly items: ReadonlyArray<WatchActivityItem>;
}

export interface EncodedWatchApplicationContext {
  readonly context: WatchApplicationContextV1;
  readonly json: string;
  readonly byteLength: number;
  readonly truncated: boolean;
}

const textEncoder = new TextEncoder();

export function utf8ByteLength(text: string): number {
  return textEncoder.encode(text).byteLength;
}

export function assertWatchContextByteLimit(json: string): number {
  const bytes = utf8ByteLength(json);
  if (bytes > WATCH_CONTEXT_MAX_BYTES) {
    throw new Error(
      `Watch applicationContext exceeds ${WATCH_CONTEXT_MAX_BYTES} UTF-8 bytes (got ${bytes} bytes).`,
    );
  }
  return bytes;
}

function phaseRank(phase: AgentActivityPhase): number {
  switch (phase) {
    case "waiting_for_approval":
      return 0;
    case "waiting_for_input":
      return 1;
    case "failed":
      return 2;
    case "running":
    case "starting":
      return 3;
    case "completed":
    case "stale":
    default:
      return 4;
  }
}

/** Truncates a string to at most `maxBytes` UTF-8 bytes without splitting surrogate pairs. */
function clampUtf8(input: string, maxBytes: number): { readonly text: string; readonly clipped: boolean } {
  if (utf8ByteLength(input) <= maxBytes) {
    return { text: input, clipped: false };
  }
  const ellipsis = "...";
  const budget = Math.max(0, maxBytes - ellipsis.length);
  let acc = "";
  let used = 0;
  for (const ch of input) {
    const chBytes = utf8ByteLength(ch);
    if (used + chBytes > budget) break;
    acc += ch;
    used += chBytes;
  }
  return { text: budget > 0 ? `${acc}${ellipsis}` : "", clipped: true };
}

function compactItem(
  item: WatchActivityItem,
  limits: { readonly titleBytes: number; readonly projectBytes: number; readonly statusBytes: number },
): { readonly item: WatchActivityItem; readonly clipped: boolean } {
  const title = clampUtf8(item.title, limits.titleBytes);
  const project = clampUtf8(item.project, limits.projectBytes);
  const status = clampUtf8(item.status, limits.statusBytes);
  const next: WatchActivityItem = {
    environmentId: item.environmentId,
    threadId: item.threadId,
    title: title.text,
    project: project.text,
    phase: item.phase,
    status: status.text,
    ...(item.approvalId !== undefined ? { approvalId: item.approvalId } : {}),
    ...(item.actionToken !== undefined ? { actionToken: item.actionToken } : {}),
  };
  return {
    item: next,
    clipped: title.clipped || project.clipped || status.clipped,
  };
}

/**
 * Encodes a Watch `applicationContext` snapshot guaranteed to fit within <= 4096 UTF-8 bytes.
 * Urgent approval/input items are always sorted first and preserved ahead of lower-priority rows.
 */
export function encodeWatchApplicationContext(
  input: WatchSnapshotInput,
): EncodedWatchApplicationContext {
  const ordered = [...input.items].sort((a, b) => phaseRank(a.phase) - phaseRank(b.phase));
  const capped = ordered.slice(0, MAX_WATCH_ITEMS);
  let truncated = ordered.length > capped.length;

  const passes: ReadonlyArray<{
    readonly titleBytes: number;
    readonly projectBytes: number;
    readonly statusBytes: number;
  }> = [
    { titleBytes: 96, projectBytes: 48, statusBytes: 40 },
    { titleBytes: 48, projectBytes: 28, statusBytes: 24 },
    { titleBytes: 24, projectBytes: 16, statusBytes: 16 },
  ];

  for (const limits of passes) {
    const compacted: Array<WatchActivityItem> = [];
    let passClipped = truncated;
    for (const raw of capped) {
      const result = compactItem(raw, limits);
      if (result.clipped) passClipped = true;
      compacted.push(result.item);
    }

    for (let count = compacted.length; count >= 0; count--) {
      const isTruncated = passClipped || count < compacted.length;
      const context: WatchApplicationContextV1 = {
        v: 1,
        updatedAtMs: input.updatedAtMs,
        activeCount: input.activeCount,
        pendingApprovalCount: input.pendingApprovalCount,
        truncated: isTruncated,
        items: compacted.slice(0, count),
      };
      const json = JSON.stringify(context);
      const byteLength = utf8ByteLength(json);
      if (byteLength <= WATCH_CONTEXT_MAX_BYTES) {
        return { context, json, byteLength, truncated: isTruncated };
      }
    }
  }

  const minimalContext: WatchApplicationContextV1 = {
    v: 1,
    updatedAtMs: input.updatedAtMs,
    activeCount: input.activeCount,
    pendingApprovalCount: input.pendingApprovalCount,
    truncated: true,
    items: [],
  };
  const json = JSON.stringify(minimalContext);
  const byteLength = assertWatchContextByteLimit(json);
  return { context: minimalContext, json, byteLength, truncated: true };
}
