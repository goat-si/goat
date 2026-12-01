// Pure projection helpers and host-card selector for app-owned child subagent timeline rows
// (`child.started` / `child.reported`) and quiet delegated-task completion notifications.
import { useRef, useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client.ts";
import type { ThreadCard } from "../../../../host/wire.ts";
import type { ServerProviderEntry } from "../../../../providers/wire.ts";

export interface ChildCardMeta {
  readonly title: string;
  readonly providerInstanceId: string;
  readonly model: string;
  readonly driver: string;
}

export type ChildCardsById = Readonly<Record<string, ChildCardMeta>>;

export type EncodedTurnItem = Record<string, unknown> & {
  readonly id: string;
  readonly runId: string | null;
};

export type ChildSubagentStatus = "completed" | "failed" | "interrupted";
export type ChildNotificationOutcome = "completed" | "failed" | "cancelled";

export const EMPTY_CHILD_CARDS: ChildCardsById = Object.freeze({});

const PROVIDER_SLUG_PATTERN = /^[a-zA-Z][a-zA-Z0-9_-]{0,63}$/;
const CHILD_WAKE_HEADER_PATTERN = /^\[child thread ([^\s\]]+) "(.*)" finished: ([^\]]+)\](?:\r?\n|$)/;
const noopSubscribe = () => () => {};

export interface ParsedChildWakeHeader {
  readonly childThreadId: string;
  readonly title: string;
  readonly status: string;
}

/**
 * Parses the host's child-completion wake header (`[child thread <id> "<title>" finished: <status>]`)
 * so checkpoint-replayed child wakes recover their status and title while `origin.report` / remote
 * dispatch inputs (`<remote_reports>...`, also tagged `from.kind === "child"`) stay untouched.
 */
export function parseChildCompletionWakeHeader(
  text: string,
  expectedChildThreadId?: string,
): ParsedChildWakeHeader | null {
  const match = CHILD_WAKE_HEADER_PATTERN.exec(text);
  if (!match) return null;
  const childThreadId = match[1]?.trim() ?? "";
  const title = match[2]?.trim() ?? "";
  const status = match[3]?.trim() ?? "";
  if (!childThreadId || !status) return null;
  if (expectedChildThreadId && expectedChildThreadId !== childThreadId) return null;
  return { childThreadId, title, status };
}

/**
 * Extracts the first non-empty line, collapses internal whitespace, and truncates cleanly
 * to `maxLen` characters (appending `…` when truncated).
 */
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

/**
 * Validates a provider instance or driver slug against v1's `slugSchema` pattern so
 * `OrchestrationV2ProjectedTurnItem` decoding never rejects a child subagent row.
 */
export function validProviderSlug(value: string | null | undefined, fallback = "unknown"): string {
  const trimmed = value?.trim();
  if (trimmed && PROVIDER_SLUG_PATTERN.test(trimmed)) return trimmed;
  const trimmedFallback = fallback.trim();
  if (PROVIDER_SLUG_PATTERN.test(trimmedFallback)) return trimmedFallback;
  return "unknown";
}

/** Maps a GOAT 2 `child.reported` status to v1's `subagent` turn item status. */
export function mapChildSubagentStatus(status: string): ChildSubagentStatus {
  if (status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "interrupted";
}

/** Maps a GOAT 2 `child.reported` status to v1's `notification` outcome. */
export function mapChildNotificationOutcome(status: string | undefined): ChildNotificationOutcome {
  if (status === undefined || status === "completed") return "completed";
  if (status === "failed") return "failed";
  return "cancelled";
}

function resolveProviderSlugs(childCard: ChildCardMeta | undefined): {
  readonly providerInstanceId: string;
  readonly driver: string;
} {
  const providerInstanceId = validProviderSlug(childCard?.providerInstanceId);
  const driver = validProviderSlug(childCard?.driver, providerInstanceId);
  return { providerInstanceId, driver };
}

function resolveSubagentTitle(childCard: ChildCardMeta | undefined, task: string): string {
  const cardTitle = childCard?.title.trim();
  if (cardTitle) return cardTitle;
  const taskTitle = firstLine(task, 80);
  if (taskTitle) return taskTitle;
  return "Subagent";
}

export interface BuildChildStartedSubagentInput {
  readonly threadId: string;
  readonly runId: string | null;
  readonly childThreadId: string;
  readonly task: string;
  readonly at: string;
  readonly ordinal: number;
  readonly childCard?: ChildCardMeta | undefined;
}

/** Builds an encoded v1 `app_owned` `subagent` item from a `child.started` log line. */
export function buildChildStartedSubagentItem(input: BuildChildStartedSubagentInput): EncodedTurnItem {
  const { providerInstanceId, driver } = resolveProviderSlugs(input.childCard);
  return {
    id: `child:${input.childThreadId}`,
    threadId: input.threadId,
    runId: input.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.ordinal,
    status: "running",
    title: resolveSubagentTitle(input.childCard, input.task),
    startedAt: input.at,
    completedAt: null,
    updatedAt: input.at,
    type: "subagent",
    origin: "app_owned",
    subagentId: input.childThreadId,
    childThreadId: input.childThreadId,
    prompt: input.task,
    providerInstanceId,
    driver,
    result: null,
  };
}

export interface ApplyChildStartedInput extends BuildChildStartedSubagentInput {
  readonly existing?: EncodedTurnItem | undefined;
}

/** Updates an existing `child:<id>` row in place if already created, or builds a new one. */
export function applyChildStartedSubagentItem(input: ApplyChildStartedInput): {
  readonly entry: EncodedTurnItem;
  readonly isNew: boolean;
} {
  if (!input.existing) {
    return { entry: buildChildStartedSubagentItem(input), isNew: true };
  }
  const { providerInstanceId, driver } = resolveProviderSlugs(input.childCard);
  const existing = input.existing;
  existing["status"] = "running";
  existing["prompt"] = input.task;
  existing["title"] = resolveSubagentTitle(input.childCard, input.task);
  existing["startedAt"] = input.at;
  existing["completedAt"] = null;
  existing["updatedAt"] = input.at;
  existing["providerInstanceId"] = providerInstanceId;
  existing["driver"] = driver;
  existing["result"] = null;
  return { entry: existing, isNew: false };
}

export interface ApplyChildReportedInput {
  readonly threadId: string;
  readonly runId: string | null;
  readonly childThreadId: string;
  readonly status: string;
  readonly summary: string;
  readonly at: string;
  readonly ordinal: number;
  readonly existing?: EncodedTurnItem | undefined;
  readonly childCard?: ChildCardMeta | undefined;
}

/**
 * Updates an existing `child:<id>` subagent item in place on `child.reported`, or creates a
 * standalone completed entry when replay began after `child.started`.
 */
export function applyChildReportedSubagentItem(input: ApplyChildReportedInput): {
  readonly entry: EncodedTurnItem;
  readonly isNew: boolean;
} {
  const mappedStatus = mapChildSubagentStatus(input.status);
  const result = input.summary.length > 0 ? input.summary : null;

  if (input.existing) {
    const existing = input.existing;
    const startedAt = typeof existing["startedAt"] === "string" ? existing["startedAt"] : null;
    if (startedAt !== null && Date.parse(startedAt) >= Date.parse(input.at)) {
      existing["startedAt"] = null;
    }
    existing["status"] = mappedStatus;
    existing["result"] = result;
    existing["completedAt"] = input.at;
    existing["updatedAt"] = input.at;
    if (input.childCard) {
      const cardTitle = input.childCard.title.trim();
      if (cardTitle) existing["title"] = cardTitle;
      const { providerInstanceId, driver } = resolveProviderSlugs(input.childCard);
      existing["providerInstanceId"] = providerInstanceId;
      existing["driver"] = driver;
    }
    return { entry: existing, isNew: false };
  }

  const { providerInstanceId, driver } = resolveProviderSlugs(input.childCard);
  const cardTitle = input.childCard?.title.trim();
  const entry: EncodedTurnItem = {
    id: `child:${input.childThreadId}`,
    threadId: input.threadId,
    runId: input.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.ordinal,
    status: mappedStatus,
    title: cardTitle || "Subagent",
    startedAt: null,
    completedAt: input.at,
    updatedAt: input.at,
    type: "subagent",
    origin: "app_owned",
    subagentId: input.childThreadId,
    childThreadId: input.childThreadId,
    prompt: "",
    providerInstanceId,
    driver,
    result,
  };
  return { entry, isNew: true };
}

/** Reads the projected `title` string from an encoded subagent item, if non-empty. */
export function subagentItemTitle(entry: EncodedTurnItem | undefined): string | undefined {
  if (!entry) return undefined;
  const title = entry["title"];
  if (typeof title !== "string") return undefined;
  const trimmed = title.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

interface DelegatedTaskWakeRecord {
  readonly taskId: string;
  readonly childThreadId?: string | undefined;
  title: string;
  outcome: ChildNotificationOutcome;
}

export interface CoalescedNotificationState {
  readonly records: DelegatedTaskWakeRecord[];
}

function resolveWakeTitle(
  childCard: ChildCardMeta | undefined,
  existingSubagentTitle: string | undefined,
  childThreadId: string | undefined,
): string {
  const cardTitle = childCard?.title.trim();
  if (cardTitle) return cardTitle;
  const subagentTitle = existingSubagentTitle?.trim();
  if (subagentTitle) return subagentTitle;
  const trimmedChildId = childThreadId?.trim();
  if (trimmedChildId) return trimmedChildId;
  return "subagent";
}

function formatSingleWakeSummary(title: string, outcome: ChildNotificationOutcome): string {
  if (outcome === "failed") return `Delegated task "${title}" failed`;
  if (outcome === "cancelled") return `Delegated task "${title}" stopped`;
  return `Delegated task "${title}" finished`;
}

function formatCoalescedWakeSummary(records: readonly DelegatedTaskWakeRecord[]): string {
  const first = records[0];
  if (records.length === 1 && first) {
    return formatSingleWakeSummary(first.title, first.outcome);
  }
  const titles = records.map((record) => record.title).join(", ");
  const allFailed = records.every((record) => record.outcome === "failed");
  if (allFailed) return `${records.length} delegated tasks failed: ${titles}`;
  const allCancelled = records.every((record) => record.outcome === "cancelled");
  if (allCancelled) return `${records.length} delegated tasks stopped: ${titles}`;
  return `${records.length} delegated tasks finished: ${titles}`;
}

function combineWakeOutcomes(records: readonly DelegatedTaskWakeRecord[]): ChildNotificationOutcome {
  if (records.some((record) => record.outcome === "failed")) return "failed";
  if (records.length > 0 && records.every((record) => record.outcome === "cancelled")) return "cancelled";
  return "completed";
}

function buildDelegatedTaskSource(records: readonly DelegatedTaskWakeRecord[]): {
  readonly kind: "delegated_task";
  readonly taskIds: readonly string[];
  readonly childThreadId?: string;
} {
  const taskIds = records.map((record) => record.taskId);
  const distinctChildIds = new Set<string>();
  for (const record of records) {
    if (record.childThreadId) distinctChildIds.add(record.childThreadId);
  }
  const soleChildId =
    records.length === 1 && distinctChildIds.size === 1
      ? records[0]?.childThreadId
      : distinctChildIds.size === 1 && records.every((record) => record.childThreadId !== undefined)
        ? records[0]?.childThreadId
        : undefined;
  return soleChildId
    ? { kind: "delegated_task", taskIds, childThreadId: soleChildId }
    : { kind: "delegated_task", taskIds };
}

export interface AppendChildWakeNotificationInput {
  readonly order: EncodedTurnItem[];
  readonly coalescedNotices: WeakMap<EncodedTurnItem, CoalescedNotificationState>;
  readonly threadId: string;
  readonly runId: string;
  readonly inputId: string;
  readonly at: string;
  readonly childThreadId?: string | undefined;
  readonly childCard?: ChildCardMeta | undefined;
  readonly existingSubagentTitle?: string | undefined;
  readonly reportedStatus?: string | undefined;
  readonly nextOrdinal: () => number;
}

/**
 * Emits a quiet v1 `notification` (`source.kind === "delegated_task"`) for a child wake input,
 * coalescing consecutive child wakes delivered back-to-back in the same run into one row.
 */
export function appendOrCoalesceChildWakeNotification(input: AppendChildWakeNotificationInput): EncodedTurnItem {
  const trimmedChildId = input.childThreadId?.trim() || undefined;
  const taskId = trimmedChildId ?? input.inputId;
  const outcome = mapChildNotificationOutcome(input.reportedStatus);
  const title = resolveWakeTitle(input.childCard, input.existingSubagentTitle, trimmedChildId);

  const previous = input.order[input.order.length - 1];
  const previousState = previous && previous.runId === input.runId ? input.coalescedNotices.get(previous) : undefined;
  if (previous && previousState) {
    const existingRecord = previousState.records.find((record) => record.taskId === taskId);
    if (existingRecord) {
      existingRecord.title = title;
      existingRecord.outcome = outcome;
    } else {
      previousState.records.push({ taskId, childThreadId: trimmedChildId, title, outcome });
    }
    previous["source"] = buildDelegatedTaskSource(previousState.records);
    previous["outcome"] = combineWakeOutcomes(previousState.records);
    previous["summary"] = formatCoalescedWakeSummary(previousState.records);
    previous["completedAt"] = input.at;
    previous["updatedAt"] = input.at;
    return previous;
  }

  const records: DelegatedTaskWakeRecord[] = [{ taskId, childThreadId: trimmedChildId, title, outcome }];
  const entry: EncodedTurnItem = {
    id: `input:${input.inputId}`,
    threadId: input.threadId,
    runId: input.runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: input.nextOrdinal(),
    status: "completed",
    title: null,
    startedAt: input.at,
    completedAt: input.at,
    updatedAt: input.at,
    type: "notification",
    source: buildDelegatedTaskSource(records),
    outcome,
    summary: formatCoalescedWakeSummary(records),
  };
  input.coalescedNotices.set(entry, { records });
  input.order.push(entry);
  return entry;
}

function providerDriverLookup(
  providers: readonly ServerProviderEntry[] | null,
  providerInstanceId: string,
): string {
  if (providers) {
    for (const provider of providers) {
      if (provider.instanceId === providerInstanceId) {
        return provider.driver;
      }
    }
  }
  return providerInstanceId;
}

/** Pure selector extracting `ChildCardsById` for direct children of `threadId`. */
export function selectChildCardsForThread(
  cards: Readonly<Record<string, ThreadCard>>,
  threadId: string,
  providers: readonly ServerProviderEntry[] | null,
): ChildCardsById {
  let result: Record<string, ChildCardMeta> | null = null;
  for (const card of Object.values(cards)) {
    if (card.parent?.threadId !== threadId) continue;
    if (!result) result = {};
    const providerInstanceId = card.engine.providerInstanceId;
    result[card.id] = {
      title: card.title,
      providerInstanceId,
      model: card.engine.modelSelection.model,
      driver: providerDriverLookup(providers, providerInstanceId),
    };
  }
  return result ?? EMPTY_CHILD_CARDS;
}

/** Shallow per-child equality for `ChildCardsById`. */
export function childCardsEqual(a: ChildCardsById, b: ChildCardsById): boolean {
  if (a === b) return true;
  const keysA = Object.keys(a);
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    const left = a[key];
    const right = b[key];
    if (!left || !right) return false;
    if (
      left.title !== right.title ||
      left.providerInstanceId !== right.providerInstanceId ||
      left.model !== right.model ||
      left.driver !== right.driver
    ) {
      return false;
    }
  }
  return true;
}

interface ChildCardsCache {
  cards: Readonly<Record<string, ThreadCard>> | null;
  threadId: string;
  providers: readonly ServerProviderEntry[] | null;
  value: ChildCardsById;
}

/**
 * Safely subscribes to direct child cards of `threadId` from an optional `HostClient`.
 * Returns a referentially stable `ChildCardsById` that only changes when a child of `threadId`
 * is added, removed, or changes its `{ title, providerInstanceId, model, driver }`.
 */
export function useChildCardsForThread(
  client: HostClient | null,
  threadId: string,
  providers: readonly ServerProviderEntry[] | null,
): ChildCardsById {
  const cacheRef = useRef<ChildCardsCache>({
    cards: null,
    threadId,
    providers,
    value: EMPTY_CHILD_CARDS,
  });

  const subscribe = client ? client.subscribe : noopSubscribe;
  const getSnapshot = (): ChildCardsById => {
    if (!client) {
      if (cacheRef.current.cards !== null || cacheRef.current.value !== EMPTY_CHILD_CARDS) {
        cacheRef.current = { cards: null, threadId, providers, value: EMPTY_CHILD_CARDS };
      }
      return EMPTY_CHILD_CARDS;
    }
    const cards = client.getSnapshot().state.cards;
    const prev = cacheRef.current;
    if (prev.cards === cards && prev.threadId === threadId && prev.providers === providers) {
      return prev.value;
    }
    const next = selectChildCardsForThread(cards, threadId, providers);
    if (childCardsEqual(prev.value, next)) {
      prev.cards = cards;
      prev.threadId = threadId;
      prev.providers = providers;
      return prev.value;
    }
    cacheRef.current = { cards, threadId, providers, value: next };
    return next;
  };

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
