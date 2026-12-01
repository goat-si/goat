import {
  OrchestrationV2ConversationMessage,
  OrchestrationV2TurnItem,
  ThreadId,
  type OrchestrationV2ThreadProjection,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { encodeScopedTurnItemId, type Goat2ThreadState } from "./threadProjection.ts";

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
  readonly flushDirty: (
    state: Goat2ThreadState,
    dirtyIds: ReadonlySet<string>,
  ) => ReadonlyArray<ActiveStreamEntry>;
}

/**
 * O(1) incremental active-item streaming cache matching `projectGoat2Thread(state)` IDs and
 * ordinals deterministically without recomputing the full thread projection on `text_append`.
 */
export function createIncrementalThreadStreamCache(initialThreadId: string): IncrementalThreadStreamCache {
  let initialized = false;
  let threadId: ThreadId = ThreadId.make(initialThreadId);
  let activeRunId: string | null = null;
  let activeRunStartedAt: DateTime.Utc | null = null;
  let updatedAt: DateTime.Utc = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
  let maxOrdinal = -1;
  let baseMaxOrdinal = -1;
  const usedItemIds = new Set<string>();
  const baseUsedItemIds = new Set<string>();
  const seenMsgIds = new Set<string>();
  const baseSeenMsgIds = new Set<string>();
  const cache = new Map<string, ActiveStreamEntry>();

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

    const startedAt = activeRunStartedAt ?? updatedAt;
    const itemId = allocActiveItemId(rawId, activeRunId);
    maxOrdinal += 1;
    const base = {
      id: itemId,
      threadId,
      runId: activeRunId,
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

    let rawTurnItem: Record<string, unknown> | undefined;
    if (liveText !== undefined) {
      const kind = state.streamKinds[rawId] ?? "assistant_text";
      rawTurnItem =
        kind === "reasoning_text" || kind === "reasoning_summary_text"
          ? { ...base, type: "reasoning", text: liveText, streaming: true }
          : kind === "plan_text"
            ? { ...base, type: "proposed_plan", planId: itemId, markdown: liveText, streaming: true }
            : { ...base, type: "assistant_message", messageId: itemId, text: liveText, streaming: true };
    } else if (activeToolOut !== undefined) {
      rawTurnItem =
        activeToolOut.kind === "file_change_output"
          ? { ...base, type: "file_change", fileName: "file", diffStr: activeToolOut.text }
          : { ...base, type: "command_execution", input: "", output: activeToolOut.text };
    }
    if (rawTurnItem === undefined) return undefined;

    const decodedItem = Schema.decodeUnknownOption(OrchestrationV2TurnItem)(rawTurnItem);
    if (Option.isNone(decodedItem)) return undefined;
    const item = decodedItem.value;
    let message: OrchestrationV2ConversationMessage | undefined;
    if (item.type === "assistant_message") {
      const msgId = seenMsgIds.has(String(item.messageId)) ? String(item.id) : String(item.messageId);
      seenMsgIds.add(msgId);
      const decodedMsg = Schema.decodeUnknownOption(OrchestrationV2ConversationMessage)({
        id: msgId,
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
      });
      if (Option.isSome(decodedMsg)) message = decodedMsg.value;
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
      initialized = false;
    },
    deleteItem: (rawId) => {
      cache.delete(rawId);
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
      maxOrdinal = -1;
      baseMaxOrdinal = -1;
      usedItemIds.clear();
      baseUsedItemIds.clear();
      seenMsgIds.clear();
      baseSeenMsgIds.clear();
      cache.clear();
      const runningIds = new Set(Object.keys(state.running));
      const activeRawIds = new Set<string>([
        ...runningIds,
        ...Object.keys(state.streaming),
        ...Object.keys(state.toolOutput).filter((id) => state.toolOutput[id]?.finishedRunId === undefined),
      ]);
      const pureItemIds = new Set<string>();
      const pureMsgIds = new Set<string>();
      for (const rawId of activeRawIds) {
        const runId = state.running[rawId]?.runId ?? activeRunId;
        const item = findProjectedItem(projection.turnItems, rawId, runId);
        if (item !== undefined) {
          const message =
            item.type === "assistant_message"
              ? findProjectedMessage(projection.messages, item)
              : undefined;
          cache.set(rawId, message !== undefined ? { item, message } : { item });
          if (!runningIds.has(rawId)) {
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
        }
      }
      for (const msg of projection.messages) {
        const msgId = String(msg.id);
        seenMsgIds.add(msgId);
        if (!pureMsgIds.has(msgId)) baseSeenMsgIds.add(msgId);
      }
    },
    flushDirty: (state, dirtySet) => {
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
          (id) => state.running[id] === undefined && !cache.has(id) && state.streaming[id] !== undefined,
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
          ...Object.keys(state.streaming).filter((id) => state.running[id] === undefined),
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
  };
}
