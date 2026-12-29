// Pure projection helpers and host-card selector for app-owned child subagent timeline rows
// (`child.started` / `child.reported`) and quiet delegated-task completion notifications.
import { useRef, useSyncExternalStore } from "react";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { HostClient } from "../host/client.ts";
import { findThreadCard, matchesThreadParent, threadKeyParts } from "../host/threadIdentity.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useLocalNodeId } from "../state/fleetSnapshot.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import {
  buildDelegatedTaskSource,
  childSubagentTitle,
  combineWakeOutcomes,
  driverNamedByInstance,
  firstLine,
  formatCoalescedWakeSummary,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  resolveChildWakeTitle,
  shouldClearChildStartedAt,
  validProviderSlug,
  type ChildNotificationOutcome,
  type ChildSubagentStatus,
  type DelegatedTaskWakeRecord,
  type ParsedChildWakeHeader,
} from "@goat2/client";

export {
  firstLine,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  validProviderSlug,
  type ChildNotificationOutcome,
  type ChildSubagentStatus,
  type ParsedChildWakeHeader,
};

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


export const EMPTY_CHILD_CARDS: ChildCardsById = Object.freeze({});

const noopSubscribe = () => () => {};

function resolveProviderSlugs(childCard: ChildCardMeta | undefined): {
  readonly providerInstanceId: string;
  readonly driver: string;
} {
  const providerInstanceId = validProviderSlug(childCard?.providerInstanceId);
  const driver = validProviderSlug(childCard?.driver, providerInstanceId);
  return { providerInstanceId, driver };
}

function resolveSubagentTitle(childCard: ChildCardMeta | undefined, task: string): string {
  return childSubagentTitle(childCard?.title, task);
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
    if (shouldClearChildStartedAt(startedAt, input.at)) {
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

export interface CoalescedNotificationState {
  readonly records: DelegatedTaskWakeRecord[];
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
  const title = resolveChildWakeTitle(input.childCard?.title, input.existingSubagentTitle, trimmedChildId);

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

/** The provider list of the remote machine a thread runs on (`useMachineProviders`), null when not known. */
export type ThreadMachineProviders = readonly ServerProviderEntry[] | null;

/**
 * The driver a child card runs on: its own machine's catalog entry for the instance (this machine's for a local child,
 * the thread's machine's for a remote one), else the engine session's driver, else a driver the instance id names.
 * This machine's catalog never describes a remote child: the same instance id can name another driver there.
 */
function childCardDriver(
  card: ThreadCard,
  providers: readonly ServerProviderEntry[] | null,
  threadNodeId: string | null,
  threadMachineProviders: ThreadMachineProviders,
): string {
  const providerInstanceId = card.engine.providerInstanceId;
  const nodeId = card.machine?.nodeId ?? null;
  const catalog = nodeId === null ? providers : nodeId === threadNodeId ? threadMachineProviders : null;
  const listed = catalog?.find((provider) => provider.instanceId === providerInstanceId)?.driver;
  if (listed) return listed;
  const session = card.engineRef?.driver;
  if (typeof session === "string" && session) return session;
  if (session && typeof session === "object" && "acpRegistry" in session) return "acpRegistry";
  return driverNamedByInstance(providerInstanceId) ?? providerInstanceId;
}

/**
 * Pure selector extracting `ChildCardsById` for the children of `threadId`: a raw id or a machine-scoped key
 * (`threadKey`). Matches direct children on the thread's own machine and tasks it delegated to any machine
 * (`launchedBy.via === "delegate_task"`), never another machine's thread with the same raw id.
 * `threadMachineProviders` describes children on a remote thread's own machine; it is ignored for a local thread.
 * `localNodeId`: this machine's node id (useLocalNodeId); with it a task delegated from another machine is never a
 * child of a same-id thread here (matchesThreadParent).
 */
export function selectChildCardsForThread(
  cards: Readonly<Record<string, ThreadCard>>,
  threadId: string,
  providers: readonly ServerProviderEntry[] | null,
  threadMachineProviders: ThreadMachineProviders = null,
  localNodeId?: string | null,
): ChildCardsById {
  let result: Record<string, ChildCardMeta> | null = null;
  const parentCard = findThreadCard(cards, threadId);
  const threadNodeId = parentCard?.machine?.nodeId ?? threadKeyParts(threadId)?.nodeId ?? null;
  for (const key in cards) {
    const card = cards[key];
    if (!card) continue;
    if (!card.parent && card.launchedBy?.via !== "delegate_task") continue;
    if (!matchesThreadParent(card, threadId, cards, { parentCard, matchMode: "direct_or_delegated", localNodeId })) continue;
    if (!result) result = {};
    const providerInstanceId = card.engine.providerInstanceId;
    result[card.id] = {
      title: card.title,
      providerInstanceId,
      model: card.engine.modelSelection.model,
      driver: childCardDriver(card, providers, threadNodeId, threadMachineProviders),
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
  threadMachineProviders: ThreadMachineProviders;
  localNodeId: string | null;
  value: ChildCardsById;
}

/**
 * Safely subscribes to the child cards of `threadId` (raw id or machine-scoped key) from an optional `HostClient`.
 * Returns a referentially stable `ChildCardsById` that only changes when a child of `threadId`
 * is added, removed, or changes its `{ title, providerInstanceId, model, driver }`.
 * `threadMachineProviders` is the provider list of the remote machine the thread runs on, when the caller has it.
 */
export function useChildCardsForThread(
  client: HostClient | null,
  threadId: string,
  providers: readonly ServerProviderEntry[] | null,
  threadMachineProviders: ThreadMachineProviders = null,
): ChildCardsById {
  const localNodeId = useLocalNodeId(client !== null);
  const cacheRef = useRef<ChildCardsCache>({
    cards: null,
    threadId,
    providers,
    threadMachineProviders,
    localNodeId,
    value: EMPTY_CHILD_CARDS,
  });

  const subscribe = client ? cardsSubscribeOf(client) : noopSubscribe;
  const getSnapshot = (): ChildCardsById => {
    if (!client) {
      if (cacheRef.current.cards !== null || cacheRef.current.value !== EMPTY_CHILD_CARDS) {
        cacheRef.current = { cards: null, threadId, providers, threadMachineProviders, localNodeId, value: EMPTY_CHILD_CARDS };
      }
      return EMPTY_CHILD_CARDS;
    }
    const cards = client.getSnapshot().state.cards;
    const prev = cacheRef.current;
    if (
      prev.cards === cards &&
      prev.threadId === threadId &&
      prev.providers === providers &&
      prev.threadMachineProviders === threadMachineProviders &&
      prev.localNodeId === localNodeId
    ) {
      return prev.value;
    }
    if (
      prev.cards !== null &&
      prev.threadId === threadId &&
      prev.providers === providers &&
      prev.threadMachineProviders === threadMachineProviders &&
      prev.localNodeId === localNodeId
    ) {
      const delta = changedCardKeys(prev.cards, cards);
      if (delta !== null) {
        const bareThreadId = threadKeyParts(threadId)?.threadId ?? threadId;
        let relevant = false;
        for (const key of delta) {
          const before = prev.cards[key];
          const after = cards[key];
          if (before === after) continue;
          if (
            before?.machine?.nodeId !== after?.machine?.nodeId ||
            before?.id === bareThreadId ||
            after?.id === bareThreadId ||
            before?.parent?.threadId === bareThreadId ||
            after?.parent?.threadId === bareThreadId ||
            (before?.launchedBy?.via === "delegate_task" && before.launchedBy.threadId === bareThreadId) ||
            (after?.launchedBy?.via === "delegate_task" && after.launchedBy.threadId === bareThreadId)
          ) {
            relevant = true;
            break;
          }
        }
        if (!relevant) {
          prev.cards = cards;
          return prev.value;
        }
      }
    }
    const next = selectChildCardsForThread(cards, threadId, providers, threadMachineProviders, localNodeId);
    if (childCardsEqual(prev.value, next)) {
      prev.cards = cards;
      prev.threadId = threadId;
      prev.providers = providers;
      prev.threadMachineProviders = threadMachineProviders;
      prev.localNodeId = localNodeId;
      return prev.value;
    }
    cacheRef.current = { cards, threadId, providers, threadMachineProviders, localNodeId, value: next };
    return next;
  };

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
