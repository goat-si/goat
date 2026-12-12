// Pure helpers adapting GOAT 2 child.started/child.reported, child cards, and native subagent
// records into v1 OrchestrationV2TurnItem ("subagent" / "notification") and OrchestrationV2Subagent.
// Lifters: apps/web/src/timeline/childSubagentRows.ts & apps/web/src/agents/project.ts.
import {
  ModelSelection,
  OrchestrationV2Subagent,
  OrchestrationV2TurnItem,
} from "@goat2/contracts";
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
import {
  buildDelegatedTaskSource,
  formatCoalescedWakeSummary,
  isTerminalSubagentStatus,
  mapSubagentStatusToTurnItemStatus,
  mapTurnItemStatusToSubagentStatus,
  mergeNativeSubagentCandidate,
  parseRunIdFromByItemId,
  resolveChildCardSubagentStatus,
  resolveChildWakeTitle,
  resolveEffectiveChildTiming,
  type ChildSubagentDraft as SharedChildSubagentDraft,
  type NativeSubagentCandidate,
  type SubagentStatus,
  type SubagentTimePort,
} from "@goat2/client/subagents";
import {
  childSubagentTitle,
  firstLine,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  validProviderSlug,
  type ChildNotificationOutcome,
  type ParsedChildWakeHeader,
} from "@goat2/client/child-subagents";
import { trimNonEmpty } from "@goat2/client/provider-sanitize";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client/remote-thread-identity";

export {
  firstLine,
  isTerminalSubagentStatus,
  mapChildNotificationOutcome,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  parseRunIdFromByItemId,
  resolveChildCardSubagentStatus,
  type ChildNotificationOutcome,
  type ParsedChildWakeHeader,
  type SubagentStatus,
};

const FALLBACK_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");

const decodeModel = Schema.decodeUnknownOption(ModelSelection);
const decodeTurnItem = Schema.decodeUnknownOption(OrchestrationV2TurnItem);
const decodeSubagent = Schema.decodeUnknownOption(OrchestrationV2Subagent);

export type ChildSubagentDraft = SharedChildSubagentDraft<DateTime.Utc>;


const nonBlank = (v: string | null | undefined, fb: string): string => trimNonEmpty(v) ?? fb;

const slug = (v: string | null | undefined, fb = "unknown"): string => validProviderSlug(v, fb);

const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try {
    return DateTime.makeUnsafe(v);
  } catch {
    return null;
  }
};

const DATE_TIME_PORT: SubagentTimePort<DateTime.Utc> = {
  parse: parseDate,
  toEpochMs: DateTime.toEpochMillis,
};

export function engineDriverToString(driver: EngineDriver | string | null | undefined): string {
  if (typeof driver === "string") return driver;
  if (driver && typeof driver === "object" && "acpRegistry" in driver) {
    return driver.acpRegistry.agentId;
  }
  return "unknown";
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
  const model = trimNonEmpty(card.engine.modelSelection.model);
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
  return childSubagentTitle(card?.title, task);
}

function effectiveChildTimingAndStatus(
  draft: ChildSubagentDraft,
  card: ThreadCard | undefined,
) {
  return resolveEffectiveChildTiming(draft, card, DATE_TIME_PORT);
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
  const title = resolveChildWakeTitle(input.card?.title, input.titleFallback, scopedChildId);
  const record = {
    taskId: scopedChildId ?? input.id,
    childThreadId: scopedChildId,
    title,
    outcome,
  };
  const summary = formatCoalescedWakeSummary([record]);
  const source = buildDelegatedTaskSource([record]);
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

type NativeCandidate = NativeSubagentCandidate<DateTime.Utc>;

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
    const model = trimNonEmpty(card?.engine.modelSelection.model) ?? null;
    const timing = draft
      ? effectiveChildTimingAndStatus(draft, card)
      : (() => {
          const status = card ? resolveChildCardSubagentStatus(card) : ("idle" as const);
          const startedAt = parseDate(card?.activeRunStartedAt) ?? parseDate(card?.createdAt);
          const completedAt = isTerminalSubagentStatus(status)
            ? (parseDate(card?.latestRunCompletedAt) ?? parseDate(card?.updatedAt))
            : null;
          const updatedAt = parseDate(card?.updatedAt) ?? input.effectiveUpdatedAt;
          const result = isTerminalSubagentStatus(status) ? (trimNonEmpty(card?.latestAnswerExcerpt) ?? null) : null;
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
    nativeByKey.set(
      key,
      mergeNativeSubagentCandidate(nativeByKey.get(key), next, {
        isLive,
        activeRunId: input.activeRunId,
        toEpochMs: DateTime.toEpochMillis,
      }),
    );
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
    const childThreadId = trimNonEmpty(summary.childThreadId) ?? null;
    upsertNative({
      subagentId: nonBlank(summary.subagentId, "subagent"),
      origin: "provider_native",
      driver,
      providerInstanceId,
      runId: trimNonEmpty(summary.runId) ?? null,
      childThreadId: childThreadId ? scopeChildId(input.threadId, childThreadId) : null,
      status,
      title: trimNonEmpty(summary.title) ?? null,
      prompt: summary.task ?? "",
      model: trimNonEmpty(summary.model) ?? null,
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
    const childThreadId = trimNonEmpty(item.childThreadId) ?? null;
    const scopedChild = childThreadId ? scopeChildId(input.threadId, childThreadId) : null;
    return {
      subagentId: nonBlank(item.subagentId, item.id),
      origin,
      driver,
      providerInstanceId,
      runId: trimNonEmpty(item.runId) ?? fallbackRunId,
      childThreadId: scopedChild,
      status,
      title: trimNonEmpty(item.title) ?? null,
      prompt: item.prompt,
      model: trimNonEmpty((item as { readonly model?: string | null }).model) ?? null,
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
