// Pure helpers adapting GOAT 2 child.started/child.reported, child cards, and native subagent
// records into v1 OrchestrationV2TurnItem ("subagent" / "notification") and OrchestrationV2Subagent.
// Lifters: apps/web/src/v1/seam/goat2/timeline/childSubagentRows.ts & apps/web/src/agents/project.ts.
import {
  ModelSelection,
  OrchestrationV2Subagent,
  OrchestrationV2TurnItem,
  type OrchestrationV2TurnItemStatus,
} from "@goat/contracts";
import {
  isKnownTurnItem,
  type EngineDriver,
  type NativeAgentSummary,
  type ThreadCard,
  type TurnItem,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

const FALLBACK_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;
const CHILD_WAKE_HEADER_RE = /^\[child thread ([^\s\]]+) "(.*)" finished: ([^\]]+)\](?:\r?\n|$)/;
const MCP_BY_ITEM_RUN_RE = /^mcp:([^:]+):/;

const decodeModel = Schema.decodeUnknownOption(ModelSelection);
const decodeTurnItem = Schema.decodeUnknownOption(OrchestrationV2TurnItem);
const decodeSubagent = Schema.decodeUnknownOption(OrchestrationV2Subagent);

export type SubagentStatus = OrchestrationV2Subagent["status"];
export type ChildNotificationOutcome = "completed" | "failed" | "cancelled";

export interface ChildSubagentDraft {
  readonly seq: number;
  lastSeq: number;
  readonly childThreadId: string;
  runId: string | null;
  task: string;
  status: SubagentStatus;
  reportedStatus?: string | undefined;
  result: string | null;
  startedAt: DateTime.Utc | null;
  completedAt: DateTime.Utc | null;
  updatedAt: DateTime.Utc;
}

export interface ParsedChildWakeHeader {
  readonly childThreadId: string;
  readonly title: string;
  readonly status: string;
}

const optStr = (v: string | null | undefined): string | undefined => {
  const s = typeof v === "string" ? v.trim() : "";
  return s.length > 0 ? s : undefined;
};

const nonBlank = (v: string | null | undefined, fb: string): string => optStr(v) ?? fb;

const slug = (v: string | null | undefined, fb = "unknown"): string => {
  const s = optStr(v) ?? "";
  if (s.length > 0 && s.length <= 64 && SLUG_RE.test(s)) return s;
  const f = optStr(fb) ?? "";
  return f.length > 0 && f.length <= 64 && SLUG_RE.test(f) ? f : "unknown";
};

const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try {
    return DateTime.makeUnsafe(v);
  } catch {
    return null;
  }
};

export function engineDriverToString(driver: EngineDriver | string | null | undefined): string {
  if (typeof driver === "string") return driver;
  if (driver && typeof driver === "object" && "acpRegistry" in driver) {
    return driver.acpRegistry.agentId;
  }
  return "unknown";
}

export function firstLine(text: string, maxLen = 80): string {
  if (maxLen <= 0) return "";
  for (const rawLine of text.split(/\r?\n/)) {
    const normalized = rawLine.trim().replace(/\s+/g, " ");
    if (normalized.length === 0) continue;
    if (normalized.length <= maxLen) return normalized;
    if (maxLen === 1) return "…";
    return `${normalized.slice(0, maxLen - 1).trimEnd()}…`;
  }
  return "";
}

export function parseRunIdFromByItemId(byItemId: string | null | undefined): string | null {
  if (!byItemId) return null;
  const match = MCP_BY_ITEM_RUN_RE.exec(byItemId);
  const runId = match?.[1]?.trim();
  return runId && runId.length > 0 ? runId : null;
}

export function parseChildCompletionWakeHeader(
  text: string,
  expectedChildThreadId?: string,
): ParsedChildWakeHeader | null {
  const match = CHILD_WAKE_HEADER_RE.exec(text);
  if (!match) return null;
  const childThreadId = match[1]?.trim() ?? "";
  const title = match[2]?.trim() ?? "";
  const status = match[3]?.trim() ?? "";
  if (!childThreadId || !status) return null;
  if (expectedChildThreadId && expectedChildThreadId !== childThreadId) return null;
  return { childThreadId, title, status };
}

export function mapChildSubagentStatus(status: string): "completed" | "failed" | "interrupted" {
  if (status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "interrupted";
}

export function mapChildNotificationOutcome(status: string | undefined): ChildNotificationOutcome {
  if (status === undefined || status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "cancelled";
}

function mapTurnItemStatusToSubagentStatus(status: string): SubagentStatus {
  switch (status) {
    case "idle":
    case "pending":
    case "running":
    case "waiting":
    case "completed":
    case "failed":
    case "cancelled":
    case "interrupted":
      return status;
    default:
      return "running";
  }
}

function mapSubagentStatusToTurnItemStatus(status: SubagentStatus): OrchestrationV2TurnItemStatus {
  switch (status) {
    case "pending":
    case "running":
    case "waiting":
    case "completed":
    case "failed":
    case "cancelled":
    case "interrupted":
      return status;
    case "idle":
      return "completed";
  }
}

export function isTerminalSubagentStatus(status: SubagentStatus): boolean {
  return status === "completed" || status === "failed" || status === "cancelled" || status === "interrupted";
}

export function resolveChildCardSubagentStatus(
  card: ThreadCard,
  reportedStatus?: string,
): SubagentStatus {
  if (card.fenced) return "interrupted";
  if (card.archivedAt !== null) {
    if (card.latestRunOutcome) return mapChildSubagentStatus(card.latestRunOutcome);
    if (reportedStatus) return mapChildSubagentStatus(reportedStatus);
    return "completed";
  }
  if (card.status === "needs_you") return "waiting";
  if (card.status === "queued") return "pending";
  if (card.activeRunId != null || card.status === "running") return "running";
  if (card.status === "failed") return "failed";
  if (reportedStatus) return mapChildSubagentStatus(reportedStatus);
  if (card.latestRunOutcome) return mapChildSubagentStatus(card.latestRunOutcome);
  return "idle";
}

function scopeChildId(parentThreadId: string, childId: string, card?: ThreadCard): string {
  if (card?.machine) {
    return encodeRemoteMachineThreadId(card.machine.nodeId, card.id);
  }
  const remote = decodeRemoteMachineThreadId(parentThreadId);
  return remote ? encodeRemoteMachineThreadId(remote.nodeId, childId) : childId;
}

function sanitizeCardModelSelection(card: ThreadCard | undefined) {
  if (!card) return undefined;
  const instanceId = slug(card.engine.modelSelection.instanceId, slug(card.engine.providerInstanceId, "codex"));
  const model = optStr(card.engine.modelSelection.model);
  if (!model) return undefined;
  const candidate =
    card.engine.modelSelection.options != null
      ? { instanceId, model, options: card.engine.modelSelection.options }
      : { instanceId, model };
  const decoded = decodeModel(candidate);
  if (Option.isSome(decoded)) return decoded.value;
  const plain = decodeModel({ instanceId, model });
  return Option.isSome(plain) ? plain.value : undefined;
}

function resolveChildProvider(
  card: ThreadCard | undefined,
  fallbackInstanceId: string,
  resolveProviderDriver?: (instanceId: string) => string | undefined,
): { readonly providerInstanceId: string; readonly driver: string } {
  const providerInstanceId = slug(card?.engine.providerInstanceId, fallbackInstanceId);
  const rawDriver = resolveProviderDriver?.(providerInstanceId) ?? providerInstanceId;
  const driver = slug(rawDriver, providerInstanceId);
  return { providerInstanceId, driver };
}

function resolveChildTitle(card: ThreadCard | undefined, task: string): string {
  const cardTitle = card?.title.trim();
  if (cardTitle) return cardTitle;
  const line = firstLine(task, 80);
  return line || "Subagent";
}

function effectiveChildTimingAndStatus(
  draft: ChildSubagentDraft,
  card: ThreadCard | undefined,
): {
  readonly status: SubagentStatus;
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
  readonly updatedAt: DateTime.Utc;
  readonly result: string | null;
} {
  const cardUpdatedAt = parseDate(card?.updatedAt);
  const cardStatus = card ? resolveChildCardSubagentStatus(card, draft.reportedStatus) : undefined;
  const cardCompletionAt =
    card !== undefined ? (parseDate(card.latestRunCompletedAt) ?? cardUpdatedAt) : null;
  const cardOlderThanRestart =
    !card?.fenced &&
    draft.status === "running" &&
    draft.startedAt !== null &&
    cardCompletionAt !== null &&
    DateTime.toEpochMillis(cardCompletionAt) < DateTime.toEpochMillis(draft.startedAt);

  let status: SubagentStatus = draft.status;
  if (cardStatus !== undefined) {
    if (cardStatus === "running" || cardStatus === "pending" || cardStatus === "waiting") {
      status = cardStatus;
    } else if (cardOlderThanRestart) {
      // Child was restarted (new `child.started` after the cached card's last finished run):
      // keep the new run active until a fresh card or wake arrives.
      status = draft.status;
    } else if (
      (cardStatus === "failed" || cardStatus === "interrupted") &&
      cardUpdatedAt !== null &&
      DateTime.toEpochMillis(cardUpdatedAt) > DateTime.toEpochMillis(draft.updatedAt)
    ) {
      status = cardStatus;
    } else if (draft.reportedStatus !== undefined) {
      status = mapChildSubagentStatus(draft.reportedStatus);
    } else if (cardStatus !== "idle") {
      status = cardStatus;
    } else if (draft.status === "running" && card !== undefined && card.activeRunId == null) {
      // Child card is settled idle with no active run (e.g., report line missing/trimmed on replay).
      status = card.latestRunCompletedAt != null ? "completed" : "idle";
    }
  }
  const startedAt = draft.startedAt ?? parseDate(card?.activeRunStartedAt) ?? parseDate(card?.createdAt);
  const completedAt = isTerminalSubagentStatus(status)
    ? (draft.completedAt ?? parseDate(card?.latestRunCompletedAt) ?? parseDate(card?.updatedAt))
    : null;
  const updatedAt =
    cardUpdatedAt !== null && DateTime.toEpochMillis(cardUpdatedAt) > DateTime.toEpochMillis(draft.updatedAt)
      ? cardUpdatedAt
      : draft.updatedAt;
  const excerpt = optStr(card?.latestAnswerExcerpt) ?? null;
  const result = draft.result ?? (isTerminalSubagentStatus(status) ? excerpt : null);
  return { status, startedAt, completedAt, updatedAt, result };
}

export function buildChildSubagentTurnItem(input: {
  readonly id: string;
  readonly threadId: string;
  readonly ordinal: number;
  readonly draft: ChildSubagentDraft;
  readonly card?: ThreadCard | undefined;
  readonly fallbackProviderInstanceId: string;
  readonly resolveProviderDriver?: (instanceId: string) => string | undefined;
}): OrchestrationV2TurnItem | null {
  const scopedChildId = scopeChildId(input.threadId, input.draft.childThreadId, input.card);
  const { providerInstanceId, driver } = resolveChildProvider(
    input.card,
    input.fallbackProviderInstanceId,
    input.resolveProviderDriver,
  );
  const { status, startedAt, completedAt, updatedAt, result } = effectiveChildTimingAndStatus(
    input.draft,
    input.card,
  );
  const decoded = decodeTurnItem({
    id: input.id,
    threadId: input.threadId,
    runId: input.draft.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.ordinal,
    status: mapSubagentStatusToTurnItemStatus(status),
    title: resolveChildTitle(input.card, input.draft.task),
    startedAt,
    completedAt,
    updatedAt,
    type: "subagent",
    origin: "app_owned",
    subagentId: scopedChildId,
    driver,
    providerInstanceId,
    childThreadId: scopedChildId,
    prompt: input.draft.task,
    result,
  });
  return Option.isSome(decoded) ? decoded.value : null;
}

export function buildChildWakeNotificationItem(input: {
  readonly id: string;
  readonly threadId: string;
  readonly runId: string | null;
  readonly ordinal: number;
  readonly at: DateTime.Utc;
  readonly childThreadId?: string | undefined;
  readonly card?: ThreadCard | undefined;
  readonly titleFallback?: string | undefined;
  readonly reportedStatus?: string | undefined;
}): OrchestrationV2TurnItem | null {
  const outcome = mapChildNotificationOutcome(input.reportedStatus);
  const scopedChildId = input.childThreadId
    ? scopeChildId(input.threadId, input.childThreadId, input.card)
    : undefined;
  const title =
    optStr(input.card?.title) ??
    optStr(input.titleFallback) ??
    scopedChildId ??
    "subagent";
  const summary =
    outcome === "failed"
      ? `Delegated task "${title}" failed`
      : outcome === "cancelled"
        ? `Delegated task "${title}" stopped`
        : `Delegated task "${title}" finished`;
  const source =
    scopedChildId !== undefined
      ? { kind: "delegated_task", taskIds: [scopedChildId], childThreadId: scopedChildId }
      : { kind: "delegated_task", taskIds: [input.id] };
  const decoded = decodeTurnItem({
    id: input.id,
    threadId: input.threadId,
    runId: input.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.ordinal,
    status: "completed",
    title: null,
    startedAt: input.at,
    completedAt: input.at,
    updatedAt: input.at,
    type: "notification",
    source,
    outcome,
    summary,
  });
  return Option.isSome(decoded) ? decoded.value : null;
}

interface NativeCandidate {
  readonly subagentId: string;
  readonly origin: "provider_native" | "app_owned";
  readonly driver: string;
  readonly providerInstanceId: string;
  readonly runId: string | null;
  readonly childThreadId: string | null;
  readonly status: SubagentStatus;
  readonly title: string | null;
  readonly prompt: string;
  readonly model: string | null;
  readonly progress?: string | undefined;
  readonly result: string | null;
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
  readonly updatedAt: DateTime.Utc;
  readonly lastSeq: number;
}

function earliestDate(a: DateTime.Utc | null, b: DateTime.Utc | null): DateTime.Utc | null {
  if (a === null) return b;
  if (b === null) return a;
  return DateTime.toEpochMillis(a) <= DateTime.toEpochMillis(b) ? a : b;
}

function latestDate(a: DateTime.Utc, b: DateTime.Utc): DateTime.Utc {
  return DateTime.toEpochMillis(a) >= DateTime.toEpochMillis(b) ? a : b;
}

export function projectGoat2Subagents(input: {
  readonly threadId: string;
  readonly fallbackProviderInstanceId: string;
  readonly activeRunId: string | null;
  readonly latestRunId: string | null;
  readonly effectiveUpdatedAt: DateTime.Utc;
  readonly childDrafts: ReadonlyMap<string, ChildSubagentDraft>;
  readonly childCardsById: ReadonlyMap<string, ThreadCard>;
  readonly nativeAgents?: ReadonlyArray<NativeAgentSummary> | undefined;
  readonly completedSubagentItems: ReadonlyArray<{ readonly seq: number; readonly runId: string; readonly item: TurnItem }>;
  readonly runningItems: Readonly<Record<string, TurnItem>>;
  readonly resolveProviderDriver?: (instanceId: string) => string | undefined;
}): Array<OrchestrationV2Subagent> {
  const out: Array<OrchestrationV2Subagent> = [];
  const seenChildIds = new Set<string>();
  const parentFallbackRunId = input.activeRunId ?? input.latestRunId;

  const pushAppOwned = (
    rawChildId: string,
    draft: ChildSubagentDraft | undefined,
    card: ThreadCard | undefined,
  ) => {
    const scopedChildId = scopeChildId(input.threadId, rawChildId, card);
    if (seenChildIds.has(scopedChildId)) return;
    seenChildIds.add(scopedChildId);
    const { providerInstanceId, driver } = resolveChildProvider(
      card,
      input.fallbackProviderInstanceId,
      input.resolveProviderDriver,
    );
    const modelSelection = sanitizeCardModelSelection(card);
    const model = optStr(card?.engine.modelSelection.model) ?? null;
    const timing = draft
      ? effectiveChildTimingAndStatus(draft, card)
      : (() => {
          const status = card ? resolveChildCardSubagentStatus(card) : ("idle" as const);
          const startedAt = parseDate(card?.activeRunStartedAt) ?? parseDate(card?.createdAt);
          const completedAt = isTerminalSubagentStatus(status)
            ? (parseDate(card?.latestRunCompletedAt) ?? parseDate(card?.updatedAt))
            : null;
          const updatedAt = parseDate(card?.updatedAt) ?? input.effectiveUpdatedAt;
          const result = isTerminalSubagentStatus(status) ? (optStr(card?.latestAnswerExcerpt) ?? null) : null;
          return { status, startedAt, completedAt, updatedAt, result };
        })();
    const runId =
      draft?.runId ??
      (timing.status === "running" || timing.status === "pending" || timing.status === "waiting"
        ? parentFallbackRunId
        : null);
    const title = resolveChildTitle(card, draft?.task ?? "");
    const decoded = decodeSubagent({
      memoryGrantCeiling: "none",
      id: scopedChildId,
      threadId: input.threadId,
      runId,
      parentNodeId: nonBlank(runId, input.threadId),
      origin: "app_owned",
      createdBy: "agent",
      driver,
      providerInstanceId,
      providerThreadId: null,
      childThreadId: scopedChildId,
      nativeTaskRef: null,
      prompt: draft?.task ?? "",
      title,
      model,
      ...(modelSelection !== undefined ? { modelSelection } : {}),
      status: timing.status,
      result: timing.result,
      startedAt: timing.startedAt,
      completedAt: timing.completedAt,
      updatedAt: timing.updatedAt,
    });
    if (Option.isSome(decoded)) out.push(decoded.value);
  };

  const findCardForDraft = (bareChildId: string): { readonly key: string; readonly card: ThreadCard | undefined } => {
    const remote = decodeRemoteMachineThreadId(input.threadId);
    if (remote) {
      const scopedKey = encodeRemoteMachineThreadId(remote.nodeId, bareChildId);
      const scoped = input.childCardsById.get(scopedKey);
      if (scoped !== undefined) return { key: scopedKey, card: scoped };
    }
    const localCard = input.childCardsById.get(bareChildId);
    if (localCard !== undefined && (!localCard.machine || localCard.machine.nodeId === remote?.nodeId)) {
      return { key: bareChildId, card: localCard };
    }
    return { key: bareChildId, card: undefined };
  };

  const matchedKeys = new Set<string>();
  for (const [childId, draft] of input.childDrafts) {
    const found = findCardForDraft(childId);
    if (found.card !== undefined) matchedKeys.add(found.key);
    pushAppOwned(childId, draft, found.card);
  }
  for (const [cardKey, card] of input.childCardsById) {
    if (!matchedKeys.has(cardKey) && !input.childDrafts.has(cardKey)) {
      pushAppOwned(card.id, undefined, card);
    }
  }

  // Merge provider-native (and any direct TurnItem::Subagent) records across caughtUp, completed, and live running items.
  const nativeByKey = new Map<string, NativeCandidate>();
  const upsertNative = (next: NativeCandidate, isLive = false) => {
    const key = `${next.origin}\0${next.driver}\0${next.subagentId}`;
    const prev = nativeByKey.get(key);
    if (!prev) {
      nativeByKey.set(key, next);
      return;
    }
    const prevMs = DateTime.toEpochMillis(prev.updatedAt);
    const nextMs = DateTime.toEpochMillis(next.updatedAt);
    if (isLive) {
      const reopens = prev.status === "completed" && next.status === "running" && nextMs > prevMs;
      const sameOrNewerRun = !prev.runId || !next.runId || prev.runId === next.runId || next.runId === input.activeRunId;
      if (!reopens && (isTerminalSubagentStatus(prev.status) || !sameOrNewerRun || prevMs > nextMs)) {
        return;
      }
      nativeByKey.set(key, {
        ...next,
        title: next.title ?? prev.title,
        prompt: next.prompt || prev.prompt,
        model: next.model ?? prev.model,
        startedAt: earliestDate(prev.startedAt, next.startedAt),
        updatedAt: latestDate(prev.updatedAt, next.updatedAt),
        lastSeq: prev.lastSeq,
      });
      return;
    }
    const newer =
      next.lastSeq > prev.lastSeq ||
      (next.lastSeq === prev.lastSeq &&
        (nextMs > prevMs ||
          (nextMs === prevMs && isTerminalSubagentStatus(next.status) && !isTerminalSubagentStatus(prev.status))));
    const base = newer ? next : prev;
    const other = newer ? prev : next;
    nativeByKey.set(key, {
      ...base,
      title: base.title ?? other.title,
      prompt: base.prompt || other.prompt,
      model: base.model ?? other.model,
      progress: base.progress ?? other.progress,
      result: base.result ?? other.result,
      childThreadId: base.childThreadId ?? other.childThreadId,
      startedAt: earliestDate(prev.startedAt, next.startedAt),
      updatedAt: latestDate(prev.updatedAt, next.updatedAt),
    });
  };

  for (const summary of input.nativeAgents ?? []) {
    const rawDriver = engineDriverToString(summary.driver);
    const driver = slug(rawDriver, input.fallbackProviderInstanceId);
    const providerInstanceId = slug(
      input.fallbackProviderInstanceId,
      driver,
    );
    const status = mapTurnItemStatusToSubagentStatus(summary.status);
    const firstAt = parseDate(summary.firstAt);
    const lastAt = parseDate(summary.lastAt) ?? firstAt ?? input.effectiveUpdatedAt;
    const childThreadId = optStr(summary.childThreadId) ?? null;
    upsertNative({
      subagentId: nonBlank(summary.subagentId, "subagent"),
      origin: "provider_native",
      driver,
      providerInstanceId,
      runId: optStr(summary.runId) ?? null,
      childThreadId: childThreadId ? scopeChildId(input.threadId, childThreadId) : null,
      status,
      title: optStr(summary.title) ?? null,
      prompt: summary.task ?? "",
      model: optStr(summary.model) ?? null,
      result: null,
      startedAt: firstAt,
      completedAt: isTerminalSubagentStatus(status) ? lastAt : null,
      updatedAt: lastAt,
      lastSeq: summary.lastSeq,
    });
  }

  const candidateFromTurnItem = (
    item: TurnItem,
    fallbackRunId: string | null,
    seq: number,
  ): NativeCandidate | null => {
    if (!isKnownTurnItem(item) || item.type !== "subagent") return null;
    const origin = item.origin === "provider_native" ? "provider_native" : "app_owned";
    const providerInstanceId = slug(item.providerInstanceId, input.fallbackProviderInstanceId);
    const driver = slug(item.driver, input.resolveProviderDriver?.(providerInstanceId) ?? providerInstanceId);
    const status = mapTurnItemStatusToSubagentStatus(item.status);
    const updatedAt = parseDate(item.updatedAt) ?? input.effectiveUpdatedAt;
    const startedAt = parseDate(item.startedAt) ?? updatedAt;
    const completedAt = parseDate(item.completedAt) ?? (isTerminalSubagentStatus(status) ? updatedAt : null);
    const childThreadId = optStr(item.childThreadId) ?? null;
    const scopedChild = childThreadId ? scopeChildId(input.threadId, childThreadId) : null;
    return {
      subagentId: nonBlank(item.subagentId, item.id),
      origin,
      driver,
      providerInstanceId,
      runId: optStr(item.runId) ?? fallbackRunId,
      childThreadId: scopedChild,
      status,
      title: optStr(item.title) ?? null,
      prompt: item.prompt,
      model: optStr((item as { readonly model?: string | null }).model) ?? null,
      ...(item.progress !== undefined ? { progress: item.progress } : {}),
      result: item.result ?? null,
      startedAt,
      completedAt,
      updatedAt,
      lastSeq: seq,
    };
  };

  for (const entry of input.completedSubagentItems) {
    const candidate = candidateFromTurnItem(entry.item, entry.runId, entry.seq);
    if (candidate) upsertNative(candidate, false);
  }
  for (const item of Object.values(input.runningItems)) {
    const candidate = candidateFromTurnItem(item, input.activeRunId, 0);
    if (candidate) upsertNative(candidate, true);
  }

  const seenIds = new Set(out.map((s) => String(s.id)));
  for (const candidate of nativeByKey.values()) {
    if (candidate.childThreadId !== null && seenChildIds.has(candidate.childThreadId)) continue;
    if (seenIds.has(candidate.subagentId)) continue;
    seenIds.add(candidate.subagentId);
    const nativeTaskRef =
      candidate.origin === "provider_native"
        ? { driver: candidate.driver, nativeId: candidate.subagentId, strength: "strong" as const }
        : null;
    const decoded = decodeSubagent({
      memoryGrantCeiling: "none",
      id: candidate.subagentId,
      threadId: input.threadId,
      runId: candidate.runId,
      parentNodeId: nonBlank(candidate.runId, input.threadId),
      origin: candidate.origin,
      createdBy: "agent",
      driver: candidate.driver,
      providerInstanceId: candidate.providerInstanceId,
      providerThreadId: null,
      childThreadId: candidate.childThreadId,
      nativeTaskRef,
      prompt: candidate.prompt,
      title: candidate.title,
      model: candidate.model,
      status: candidate.status,
      ...(candidate.progress !== undefined ? { progress: candidate.progress } : {}),
      result: candidate.result,
      startedAt: candidate.startedAt,
      completedAt: candidate.completedAt,
      updatedAt: candidate.updatedAt ?? FALLBACK_EPOCH,
    });
    if (Option.isSome(decoded)) out.push(decoded.value);
  }

  return out;
}
