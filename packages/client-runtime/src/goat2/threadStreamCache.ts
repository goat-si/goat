import { scopeRemoteTurnItem } from "./remoteThreadIdentity.ts";
import {
  MessageId,
  PlanId,
  RunId,
  ThreadId,
  ThreadTokenUsageSnapshot,
  TurnItemId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
} from "@goat2/contracts";
import { isKnownTurnItem, type TurnItem } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import {
  decodeScopedTurnItemId,
  encodeScopedTurnItemId,
  newestRunId,
  overlayOutput,
  projectTurnItem,
  type Goat2ThreadState,
} from "./threadProjection.ts";

export interface ActiveStreamEntry {
  readonly item: OrchestrationV2TurnItem;
  readonly message?: OrchestrationV2ConversationMessage;
}

export function findProjectedItem(
  items: ReadonlyArray<OrchestrationV2TurnItem>,
  rawItemId: string,
  runId?: string | null,
): OrchestrationV2TurnItem | undefined {
  const clean = rawItemId.trim() || "item";
  for (let i = items.length - 1; i >= 0; i--) {
    const candidate = items[i];
    if (candidate === undefined) continue;
    if (runId !== undefined && candidate.runId !== runId) continue;
    if (
      candidate.id === rawItemId ||
      candidate.id === clean ||
      (candidate.runId !== null &&
        (candidate.id === encodeScopedTurnItemId(candidate.runId, rawItemId) ||
          candidate.id === encodeScopedTurnItemId(candidate.runId, clean)))
    ) {
      return candidate;
    }
  }
  if (runId !== undefined) return findProjectedItem(items, rawItemId, undefined);
  return undefined;
}

export function findProjectedMessage(
  messages: ReadonlyArray<OrchestrationV2ConversationMessage>,
  item: OrchestrationV2TurnItem,
): OrchestrationV2ConversationMessage | undefined {
  if (item.type !== "assistant_message" && item.type !== "user_message") return undefined;
  for (let i = messages.length - 1; i >= 0; i--) {
    const msg = messages[i];
    if (msg !== undefined && (msg.id === item.messageId || String(msg.id) === String(item.id))) return msg;
  }
  return undefined;
}

export interface IncrementalThreadStreamCache {
  readonly isInitialized: () => boolean;
  readonly getThreadId: () => ThreadId;
  readonly reset: () => void;
  readonly deleteItem: (rawId: string) => void;
  readonly sync: (state: Goat2ThreadState, projection: OrchestrationV2ThreadProjection) => void;
  readonly projectItemStarted: (
    state: Goat2ThreadState,
    rawItem: TurnItem,
  ) => ActiveStreamEntry | null;
  readonly projectItemCompleted: (
    state: Goat2ThreadState,
    runId: string,
    rawItem: TurnItem,
  ) => ActiveStreamEntry | null;
  readonly flushDirty: (
    state: Goat2ThreadState,
    dirtyIds: ReadonlySet<string>,
    shouldSkipPureStreamId?: (rawId: string) => boolean,
  ) => ReadonlyArray<ActiveStreamEntry>;
  readonly projectThreadUsage: (
    state: Goat2ThreadState,
  ) => OrchestrationV2ProviderThread | null;
}

const decodeUsageSnapshot = Schema.decodeUnknownOption(ThreadTokenUsageSnapshot);

const parseUsageDate = (value: string | null | undefined): DateTime.Utc | null => {
  if (typeof value !== "string" || value.trim().length === 0) return null;
  const parsed = DateTime.make(value);
  return Option.isSome(parsed) ? parsed.value : null;
};

/**
 * O(1) incremental active-item streaming cache matching `projectGoat2Thread(state)` IDs and
 * ordinals deterministically without recomputing the full thread projection on `text_append`,
 * `item_started`, or `item.completed`.
 */
export function createIncrementalThreadStreamCache(initialThreadId: string): IncrementalThreadStreamCache {
  let initialized = false;
  let threadId: ThreadId = ThreadId.make(initialThreadId);
  let activeRunId: RunId | null = null;
  let activeRunStartedAt: DateTime.Utc | null = null;
  let updatedAt: DateTime.Utc = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
  let primaryProviderThread: OrchestrationV2ProviderThread | null = null;
  let maxOrdinal = -1;
  let baseMaxOrdinal = -1;
  const usedItemIds = new Set<string>();
  const baseUsedItemIds = new Set<string>();
  const seenMsgIds = new Set<string>();
  const baseSeenMsgIds = new Set<string>();
  const completedItemIds = new Map<string, string>();
  const completedMsgIds = new Map<string, string>();
  const runningItemIds = new Map<
    string,
    { readonly runId: string | null; readonly itemId: string; readonly msgId?: string }
  >();
  const cache = new Map<string, ActiveStreamEntry>();

  const buildAssistantMessage = (
    item: Extract<OrchestrationV2TurnItem, { readonly type: "assistant_message" }>,
    msgId: string,
  ): OrchestrationV2ConversationMessage | undefined => {
    if (typeof msgId !== "string" || typeof item.text !== "string") return undefined;
    const trimmedId = msgId.trim();
    if (trimmedId.length === 0) return undefined;
    return {
      id: MessageId.make(trimmedId),
      threadId,
      runId: item.runId,
      nodeId: null,
      role: "assistant",
      text: item.text,
      attachments: item.attachments ?? [],
      streaming: item.streaming,
      createdBy: "agent",
      creationSource: "provider",
      createdAt: item.startedAt ?? item.updatedAt,
      updatedAt: item.updatedAt,
    };
  };

  const allocActiveItemId = (rawId: string, runId: string | null): string => {
    const trimmed = rawId.trim();
    const clean = trimmed.length > 0 ? trimmed : "item";
    const chosen = !usedItemIds.has(clean)
      ? clean
      : runId !== null
        ? encodeScopedTurnItemId(runId, clean)
        : `${clean}:${usedItemIds.size + 1}`;
    usedItemIds.add(chosen);
    return chosen;
  };

  const projectItemStartedImpl = (state: Goat2ThreadState, rawItem: TurnItem): ActiveStreamEntry | null => {
    if (
      !isKnownTurnItem(rawItem) ||
      rawItem.type === "screen_cell" ||
      rawItem.type === "workspace_preparation"
    ) {
      return null;
    }
    const rawId = rawItem.id;
    const trimmed = rawId.trim();
    const clean = trimmed.length > 0 ? trimmed : "item";
    const runId = rawItem.runId ?? activeRunId;
    const prevRunning = runningItemIds.get(rawId);
    const reuseRunning = prevRunning !== undefined && prevRunning.runId === runId;

    if (!reuseRunning && !runningItemIds.has(rawId) && cache.has(rawId)) {
      cache.delete(rawId);
    }

    const targetId = reuseRunning
      ? prevRunning.itemId
      : !baseUsedItemIds.has(clean)
        ? clean
        : runId !== null
          ? encodeScopedTurnItemId(runId, clean)
          : `${clean}:${baseUsedItemIds.size + 1}`;

    const liveText = state.streaming[rawId];
    let enriched: TurnItem = targetId === rawItem.id ? rawItem : { ...rawItem, id: targetId };
    if (liveText !== undefined && isKnownTurnItem(enriched)) {
      if (enriched.type === "assistant_message" || enriched.type === "reasoning") {
        enriched = { ...enriched, text: liveText, streaming: true };
      } else if (enriched.type === "proposed_plan") {
        enriched = { ...enriched, markdown: liveText, streaming: true };
      }
    }

    const projected = projectTurnItem(scopeRemoteTurnItem(enriched, threadId));
    if (projected === null) return null;

    const out = state.toolOutput[rawId];
    const item = out !== undefined && out.finishedRunId === undefined ? overlayOutput(projected, out) : projected;

    baseUsedItemIds.add(targetId);
    usedItemIds.add(targetId);
    if (item.ordinal > baseMaxOrdinal) baseMaxOrdinal = item.ordinal;
    if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;

    let message: OrchestrationV2ConversationMessage | undefined;
    if (item.type === "assistant_message") {
      const prevMsgId = reuseRunning ? prevRunning.msgId : undefined;
      const msgId =
        prevMsgId !== undefined
          ? prevMsgId
          : baseSeenMsgIds.has(String(item.messageId))
            ? String(item.id)
            : String(item.messageId);
      baseSeenMsgIds.add(msgId);
      seenMsgIds.add(msgId);
      message = buildAssistantMessage(item, msgId);
    }

    runningItemIds.set(rawId, {
      runId,
      itemId: targetId,
      ...(message !== undefined ? { msgId: String(message.id) } : {}),
    });
    const entry: ActiveStreamEntry = message !== undefined ? { item, message } : { item };
    cache.set(rawId, entry);
    return entry;
  };

  const projectItem = (state: Goat2ThreadState, rawId: string): ActiveStreamEntry | undefined => {
    const liveText = state.streaming[rawId];
    const toolOut = state.toolOutput[rawId];
    const activeToolOut = toolOut !== undefined && toolOut.finishedRunId === undefined ? toolOut : undefined;
    const existing = cache.get(rawId);
    if (existing !== undefined) {
      let nextItem: OrchestrationV2TurnItem = existing.item;
      let nextMessage: OrchestrationV2ConversationMessage | undefined = existing.message;
      if (liveText !== undefined) {
        if (nextItem.type === "assistant_message") {
          nextItem = { ...nextItem, text: liveText, streaming: true };
          if (nextMessage !== undefined) nextMessage = { ...nextMessage, text: liveText, streaming: true };
        } else if (nextItem.type === "reasoning") {
          nextItem = { ...nextItem, text: liveText, streaming: true };
        } else if (nextItem.type === "proposed_plan") {
          nextItem = { ...nextItem, markdown: liveText, streaming: true };
        }
      } else if (activeToolOut !== undefined) {
        if (nextItem.type === "command_execution") {
          nextItem = { ...nextItem, output: activeToolOut.text };
        } else if (nextItem.type === "file_change") {
          nextItem = { ...nextItem, diffStr: activeToolOut.text };
        }
      }
      const entry: ActiveStreamEntry =
        nextMessage !== undefined ? { item: nextItem, message: nextMessage } : { item: nextItem };
      cache.set(rawId, entry);
      return entry;
    }

    const runningItem = state.running[rawId];
    if (runningItem !== undefined) {
      return projectItemStartedImpl(state, runningItem) ?? undefined;
    }

    const validLiveText = typeof liveText === "string" ? liveText : undefined;
    const validToolOut =
      activeToolOut !== undefined && typeof activeToolOut.text === "string"
        ? activeToolOut
        : undefined;
    if (validLiveText === undefined && validToolOut === undefined) return undefined;
    if (typeof threadId !== "string") return undefined;
    const trimmedThreadId = threadId.trim();
    if (trimmedThreadId.length === 0) return undefined;
    if (activeRunId !== null && (typeof activeRunId !== "string" || activeRunId.trim().length === 0)) {
      return undefined;
    }
    const startedAt = activeRunStartedAt ?? updatedAt;
    const itemId = allocActiveItemId(rawId, activeRunId);
    maxOrdinal += 1;
    if (!Number.isSafeInteger(maxOrdinal) || maxOrdinal < 0) return undefined;
    const base = {
      id: TurnItemId.make(itemId),
      threadId: ThreadId.make(trimmedThreadId),
      runId: activeRunId !== null ? RunId.make(activeRunId.trim()) : null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: maxOrdinal,
      status: "running" as const,
      title: null,
      startedAt,
      completedAt: null,
      updatedAt,
    };

    let item: OrchestrationV2TurnItem | undefined;
    if (validLiveText !== undefined) {
      const kind = state.streamKinds[rawId] ?? "assistant_text";
      item =
        kind === "reasoning_text" || kind === "reasoning_summary_text"
          ? { ...base, type: "reasoning", text: validLiveText, streaming: true }
          : kind === "plan_text"
            ? { ...base, type: "proposed_plan", planId: PlanId.make(itemId), markdown: validLiveText, streaming: true }
            : { ...base, type: "assistant_message", messageId: MessageId.make(itemId), text: validLiveText, streaming: true };
    } else if (validToolOut !== undefined) {
      item =
        validToolOut.kind === "file_change_output"
          ? { ...base, type: "file_change", fileName: "file", diffStr: validToolOut.text }
          : { ...base, type: "command_execution", input: "", output: validToolOut.text };
    }
    if (item === undefined) return undefined;

    let message: OrchestrationV2ConversationMessage | undefined;
    if (item.type === "assistant_message") {
      const msgId = seenMsgIds.has(String(item.messageId)) ? String(item.id) : String(item.messageId);
      seenMsgIds.add(msgId);
      message = buildAssistantMessage(item, msgId);
    }
    const entry: ActiveStreamEntry = message !== undefined ? { item, message } : { item };
    cache.set(rawId, entry);
    return entry;
  };

  return {
    isInitialized: () => initialized,
    getThreadId: () => threadId,
    reset: () => {
      cache.clear();
      runningItemIds.clear();
      completedItemIds.clear();
      completedMsgIds.clear();
      usedItemIds.clear();
      baseUsedItemIds.clear();
      seenMsgIds.clear();
      baseSeenMsgIds.clear();
      maxOrdinal = -1;
      baseMaxOrdinal = -1;
      primaryProviderThread = null;
      initialized = false;
    },
    deleteItem: (rawId) => {
      cache.delete(rawId);
      runningItemIds.delete(rawId);
    },
    sync: (state, projection) => {
      initialized = true;
      threadId = projection.thread.id;
      updatedAt = projection.thread.updatedAt;
      const latestRun = projection.runs[projection.runs.length - 1];
      const activeRun =
        latestRun !== undefined && (latestRun.status === "running" || latestRun.status === "waiting")
          ? latestRun
          : undefined;
      activeRunId = activeRun?.id ?? null;
      activeRunStartedAt = activeRun?.startedAt ?? null;
      primaryProviderThread = projection.providerThreads[0] ?? null;
      maxOrdinal = -1;
      baseMaxOrdinal = -1;
      usedItemIds.clear();
      baseUsedItemIds.clear();
      seenMsgIds.clear();
      baseSeenMsgIds.clear();
      completedItemIds.clear();
      completedMsgIds.clear();
      runningItemIds.clear();
      cache.clear();
      const messagesById = new Map<
        string,
        { readonly msg: OrchestrationV2ConversationMessage; readonly index: number }
      >();
      for (let i = 0; i < projection.messages.length; i += 1) {
        const msg = projection.messages[i]!;
        messagesById.set(String(msg.id), { msg, index: i });
      }
      // Exact O(1) equivalent of findProjectedMessage's reverse scan: when a reused messageId
      // matches an older run's message and item.id matches the newer run's scoped message, the
      // higher-index entry wins.
      const lookupMessage = (item: OrchestrationV2TurnItem): OrchestrationV2ConversationMessage | undefined => {
        if (item.type !== "assistant_message" && item.type !== "user_message") return undefined;
        const byMessageId = messagesById.get(String(item.messageId));
        const byItemId = messagesById.get(String(item.id));
        if (byMessageId === undefined) return byItemId?.msg;
        if (byItemId === undefined) return byMessageId.msg;
        return byItemId.index >= byMessageId.index ? byItemId.msg : byMessageId.msg;
      };
      const runningIds = new Set(Object.keys(state.running));
      const activeRawIds = new Set<string>([
        ...runningIds,
        ...Object.keys(state.streaming),
        ...Object.keys(state.toolOutput).filter((id) => state.toolOutput[id]?.finishedRunId === undefined),
      ]);
      const pureItemIds = new Set<string>();
      const pureMsgIds = new Set<string>();
      const runningProjectedIds = new Set<string>();
      for (const rawId of activeRawIds) {
        const runId = state.running[rawId]?.runId ?? activeRunId;
        const item = findProjectedItem(projection.turnItems, rawId, runId);
        if (item !== undefined) {
          const message = item.type === "assistant_message" ? lookupMessage(item) : undefined;
          cache.set(rawId, message !== undefined ? { item, message } : { item });
          if (runningIds.has(rawId)) {
            runningProjectedIds.add(String(item.id));
            runningItemIds.set(rawId, {
              runId,
              itemId: String(item.id),
              ...(message !== undefined ? { msgId: String(message.id) } : {}),
            });
          } else {
            pureItemIds.add(String(item.id));
            if (message !== undefined) pureMsgIds.add(String(message.id));
          }
        }
      }
      for (const item of projection.turnItems) {
        const idStr = String(item.id);
        usedItemIds.add(idStr);
        if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
        if (!pureItemIds.has(idStr)) {
          baseUsedItemIds.add(idStr);
          if (item.ordinal > baseMaxOrdinal) baseMaxOrdinal = item.ordinal;
          if (!runningProjectedIds.has(idStr) && item.runId !== null) {
            const decoded = decodeScopedTurnItemId(idStr);
            const cleanRawId = decoded !== null ? decoded.itemId : idStr;
            const completedKey = `${item.runId}\u0000${cleanRawId}`;
            completedItemIds.set(completedKey, idStr);
            if (item.type === "assistant_message" || item.type === "user_message") {
              const msg = lookupMessage(item);
              if (msg !== undefined) completedMsgIds.set(completedKey, String(msg.id));
            }
          }
        }
      }
      for (const msg of projection.messages) {
        const msgId = String(msg.id);
        seenMsgIds.add(msgId);
        if (!pureMsgIds.has(msgId)) baseSeenMsgIds.add(msgId);
      }
    },
    projectItemStarted: projectItemStartedImpl,
    projectItemCompleted: (state, runId, rawItem) => {
      if (
        !isKnownTurnItem(rawItem) ||
        rawItem.type === "screen_cell" ||
        rawItem.type === "workspace_preparation"
      ) {
        cache.delete(rawItem.id);
        runningItemIds.delete(rawItem.id);
        return null;
      }
      const rawId = rawItem.id;
      const trimmed = rawId.trim();
      const clean = trimmed.length > 0 ? trimmed : "item";
      const completedKey = `${runId}\u0000${clean}`;
      const prevCompletedId = completedItemIds.get(completedKey);
      const prevRunning = runningItemIds.get(rawId);
      const runningMatches =
        prevRunning !== undefined && (prevRunning.runId === null || prevRunning.runId === runId);
      // A row shown live keeps the ordinal it was shown with when it finishes, as GOAT 1 kept an item's first position
      // (TurnItemPositionStore.ts keepExisting @ 905c3e48af): the store re-places a row whose ordinal changed among the
      // engine's rows only, which moved an answer that streamed across a steer below that steer (lane ST).
      const liveOrdinal = runningMatches || cache.has(rawId) ? cache.get(rawId)?.item.ordinal : undefined;

      if (runningMatches) {
        runningItemIds.delete(rawId);
        cache.delete(rawId);
      } else if (cache.has(rawId)) {
        cache.delete(rawId);
      }

      const targetId =
        prevCompletedId ??
        (runningMatches ? prevRunning.itemId : undefined) ??
        (!baseUsedItemIds.has(clean) ? clean : encodeScopedTurnItemId(runId, clean));

      const finished = projectTurnItem(scopeRemoteTurnItem(targetId === rawItem.id ? rawItem : { ...rawItem, id: targetId }, threadId));
      if (finished === null) return null;
      // An item first seen at its completion is new: it takes the next position after everything shown. Engines count
      // ordinals per turn (Codex restarts at 0), so its own ordinal would place it among earlier turns' rows.
      const position = liveOrdinal ?? (prevCompletedId === undefined ? maxOrdinal + 1 : finished.ordinal);
      const projected = finished.ordinal !== position ? { ...finished, ordinal: position } : finished;

      const latestRunId = newestRunId(state.lines) ?? state.checkpointFold?.activeRunId ?? null;
      const out = state.toolOutput[rawId];
      const outMatches =
        out !== undefined &&
        (out.finishedRunId === runId || (out.finishedRunId === undefined && runId === latestRunId));
      const item = outMatches ? overlayOutput(projected, out) : projected;

      completedItemIds.set(completedKey, targetId);
      baseUsedItemIds.add(targetId);
      usedItemIds.add(targetId);
      if (item.ordinal > baseMaxOrdinal) baseMaxOrdinal = item.ordinal;
      if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
      const latestLineAt = state.lines[state.lines.length - 1]?.at;
      if (latestLineAt !== undefined) {
        try {
          updatedAt = DateTime.makeUnsafe(latestLineAt);
        } catch {
          // keep previous updatedAt
        }
      }

      let message: OrchestrationV2ConversationMessage | undefined;
      if (item.type === "assistant_message") {
        const prevMsgId =
          completedMsgIds.get(completedKey) ??
          (runningMatches ? prevRunning.msgId : undefined);
        const msgId =
          prevMsgId !== undefined
            ? prevMsgId
            : baseSeenMsgIds.has(String(item.messageId))
              ? String(item.id)
              : String(item.messageId);
        completedMsgIds.set(completedKey, msgId);
        baseSeenMsgIds.add(msgId);
        seenMsgIds.add(msgId);
        message = buildAssistantMessage(item, msgId);
      }

      return message !== undefined ? { item, message } : { item };
    },
    flushDirty: (state, dirtySet, shouldSkipPureStreamId) => {
      const emitted: Array<ActiveStreamEntry> = [];
      const hasPureToolCached = Object.keys(state.toolOutput).some(
        (id) =>
          state.toolOutput[id]?.finishedRunId === undefined &&
          state.running[id] === undefined &&
          cache.has(id),
      );
      const needsPureResequence =
        hasPureToolCached &&
        Array.from(dirtySet).some(
          (id) =>
            state.running[id] === undefined &&
            !cache.has(id) &&
            state.streaming[id] !== undefined &&
            !(shouldSkipPureStreamId?.(id) ?? false),
        );
      if (needsPureResequence) {
        const prevPure = new Map<string, ActiveStreamEntry>();
        for (const [id, entry] of cache) {
          if (state.running[id] === undefined) {
            prevPure.set(id, entry);
            cache.delete(id);
          }
        }
        usedItemIds.clear();
        for (const id of baseUsedItemIds) usedItemIds.add(id);
        seenMsgIds.clear();
        for (const id of baseSeenMsgIds) seenMsgIds.add(id);
        maxOrdinal = baseMaxOrdinal;
        for (const rawId of Object.keys(state.running)) {
          if (!dirtySet.has(rawId)) continue;
          const entry = projectItem(state, rawId);
          if (entry !== undefined) emitted.push(entry);
        }
        const pureOrder = [
          ...Object.keys(state.streaming).filter(
            (id) => state.running[id] === undefined && !(shouldSkipPureStreamId?.(id) ?? false),
          ),
          ...Object.keys(state.toolOutput).filter(
            (id) =>
              state.toolOutput[id]?.finishedRunId === undefined &&
              state.running[id] === undefined &&
              state.streaming[id] === undefined,
          ),
        ];
        for (const rawId of pureOrder) {
          const entry = projectItem(state, rawId);
          if (entry === undefined) continue;
          const prev = prevPure.get(rawId);
          if (
            dirtySet.has(rawId) ||
            prev === undefined ||
            prev.item.id !== entry.item.id ||
            prev.item.ordinal !== entry.item.ordinal
          ) {
            emitted.push(entry);
          }
        }
        return emitted;
      }

      const orderedIds: Array<string> = [];
      const added = new Set<string>();
      const pushIfDirty = (rawId: string) => {
        if (dirtySet.has(rawId) && !added.has(rawId)) {
          added.add(rawId);
          orderedIds.push(rawId);
        }
      };
      for (const rawId of Object.keys(state.running)) pushIfDirty(rawId);
      for (const rawId of Object.keys(state.streaming)) pushIfDirty(rawId);
      for (const rawId of Object.keys(state.toolOutput)) pushIfDirty(rawId);
      for (const rawId of dirtySet) pushIfDirty(rawId);
      for (const rawId of orderedIds) {
        const entry = projectItem(state, rawId);
        if (entry !== undefined) emitted.push(entry);
      }
      return emitted;
    },
    projectThreadUsage: (state) => {
      if (!initialized || primaryProviderThread === null || state.usage === null) return null;
      const decoded = decodeUsageSnapshot(state.usage.usage);
      if (Option.isNone(decoded)) return null;
      const usageUpdatedAt = parseUsageDate(state.usage.updatedAt);
      primaryProviderThread = {
        ...primaryProviderThread,
        contextUsage: decoded.value,
        updatedAt: usageUpdatedAt ?? primaryProviderThread.updatedAt,
      };
      return primaryProviderThread;
    },
  };
}
