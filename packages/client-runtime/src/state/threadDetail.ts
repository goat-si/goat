import type {
  Handoff,
  OrchestrationV2ConversationMessage,
  OrchestrationV2ThreadProjection,
  ScopedThreadRef,
} from "@goat2/contracts";
import { couldBeBotNoReplyPlaceholderPrefix } from "@goat2/client";
import { isHandoffPending } from "@goat2/contracts";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";

import { sameObjectIgnoringKeys } from "./sameData.ts";

import {
  deriveThreadQueueWorkflowState,
  getUserQueuedThreadRuns,
  type ThreadQueueWorkflowState,
} from "./threadWorkflows.ts";
import { deriveThreadTurnSubagents, type ThreadTurnSubagents } from "./threadSubagents.ts";
import {
  deriveUsageLimitNoticeRows,
  presentRunStop,
  presentRunStartHold,
  withoutUsageLimitNoticeRows,
  type RunStopPresentation,
  type RunStartHoldPresentation,
  type UsageLimitNoticeRows,
} from "./threadExecution.ts";
import {
  deriveThreadCheckpointSummaries,
  type ThreadCheckpointSummary,
} from "./threadCheckpoints.ts";
import type {
  EnvironmentThread,
  EnvironmentThreadStructure,
  ThreadStructure,
  ThreadStructureThread,
  ThreadStructureTurnItem,
  ThreadStructureVisibleTurnItem,
} from "./models.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE, type EnvironmentThreadState } from "./threadState.ts";
import {
  createQuestionHistoryProjector,
  derivePendingThreadRequests,
  type PendingThreadRequests,
} from "./threadRequests.ts";
import { arrayElementsEqual, parseThreadKey, threadKey } from "./entities.ts";
import { getProjectionArrayReplacementIndex } from "./orchestrationV2Projection.ts";

const EMPTY_VISIBLE_TURN_ITEMS: OrchestrationV2ThreadProjection["visibleTurnItems"] = Object.freeze(
  [],
);
const EMPTY_THREAD_STRUCTURE_TURN_ITEMS: ReadonlyArray<ThreadStructureVisibleTurnItem> =
  Object.freeze([]);
const EMPTY_CHECKPOINT_SUMMARIES: ReadonlyArray<ThreadCheckpointSummary> = Object.freeze([]);

/**
 * Changes when the agent may have changed the workspace, so file views and host images refresh.
 * File tools are explicit; commands, MCP or dynamic tools and subagents are included because
 * they can mutate the workspace without reporting the paths they touched.
 */
export function deriveWorkspaceMutationId(
  visibleTurnItems: ReadonlyArray<ThreadStructureVisibleTurnItem>,
  latestCheckpointCompletedAt: string | null,
) {
  let itemId: string | null = null;
  let runningBeforeSettled = 0;
  for (let index = visibleTurnItems.length - 1; index >= 0; index -= 1) {
    const item = visibleTurnItems[index]?.item;
    if (!item) continue;
    if (
      item.type !== "command_execution" &&
      item.type !== "file_change" &&
      item.type !== "dynamic_tool" &&
      item.type !== "subagent"
    ) {
      continue;
    }
    if (item.status === "pending" || item.status === "running" || item.status === "waiting") {
      if (itemId !== null) runningBeforeSettled += 1;
      continue;
    }
    if (itemId === null) {
      itemId = item.id;
    }
  }
  if (itemId === null && latestCheckpointCompletedAt === null) return null;
  return runningBeforeSettled === 0
    ? JSON.stringify([itemId, latestCheckpointCompletedAt])
    : JSON.stringify([itemId, latestCheckpointCompletedAt, runningBeforeSettled]);
}

type TurnItem = OrchestrationV2ThreadProjection["turnItems"][number];
type VisibleTurnItem = OrchestrationV2ThreadProjection["visibleTurnItems"][number];
type AppThread = OrchestrationV2ThreadProjection["thread"];

// Items are stripped once each: unchanged items keep their identity across
// structure changes, which the incremental timeline relies on.
const structureTurnItems = new WeakMap<TurnItem, ThreadStructureTurnItem>();
const structureVisibleTurnItems = new WeakMap<VisibleTurnItem, ThreadStructureVisibleTurnItem>();

// Queued text, attachments and attribution all come from the message, so its identity covers them.
function queueWorkflowStatesEqual(
  left: ThreadQueueWorkflowState,
  right: ThreadQueueWorkflowState,
): boolean {
  return (
    left.activeRun === right.activeRun &&
    left.isHeld === right.isHeld &&
    left.canSendNow === right.canSendNow &&
    left.canPromoteToSteer === right.canPromoteToSteer &&
    left.canReorder === right.canReorder &&
    left.queuedRuns.length === right.queuedRuns.length &&
    left.queuedRuns.every(
      (queued, index) =>
        queued.run === right.queuedRuns[index]!.run &&
        queued.message === right.queuedRuns[index]!.message,
    )
  );
}

function toThreadStructureTurnItem(item: TurnItem): ThreadStructureTurnItem {
  if (item.type !== "assistant_message" && item.type !== "reasoning") return item;
  let structure = structureTurnItems.get(item);
  if (structure === undefined) {
    const { text: _text, updatedAt: _updatedAt, ...rest } = item;
    structure = rest;
    structureTurnItems.set(item, structure);
  }
  return structure;
}

function toThreadStructureVisibleTurnItem(
  visibleItem: VisibleTurnItem,
): ThreadStructureVisibleTurnItem {
  const item = toThreadStructureTurnItem(visibleItem.item);
  if (item === visibleItem.item) return visibleItem;
  let structure = structureVisibleTurnItems.get(visibleItem);
  if (structure === undefined) {
    structure = { ...visibleItem, item };
    structureVisibleTurnItems.set(visibleItem, structure);
  }
  return structure;
}

/** Whether the structure kept every field of this row: true for all but streamed items. */
export function isCompleteTurnItemRow(row: ThreadStructureVisibleTurnItem): row is VisibleTurnItem {
  return row.item.type !== "assistant_message" && row.item.type !== "reasoning";
}

// The open thread is marked visited several times while a reply streams. Visit
// state is read from the shell, or from lastVisitedAtAtom while the thread is
// not in the shell index yet, so a mark is not structure.
function toThreadStructureThread(thread: AppThread): ThreadStructureThread {
  const { updatedAt: _updatedAt, lastVisitedAt: _lastVisitedAt, ...structure } = thread;
  return structure;
}

function toThreadStructure(projection: OrchestrationV2ThreadProjection): ThreadStructure {
  const { updatedAt: _updatedAt, ...structure } = projection;
  return {
    ...structure,
    thread: toThreadStructureThread(projection.thread),
    turnItems: projection.turnItems.map(toThreadStructureTurnItem),
    visibleTurnItems: projection.visibleTurnItems.map(toThreadStructureVisibleTurnItem),
  };
}

const STREAMED_TEXT_IGNORED_KEYS: ReadonlySet<string> = new Set(["text", "updatedAt"]);
const THREAD_STRUCTURE_IGNORED_KEYS: ReadonlySet<string> = new Set(["updatedAt", "lastVisitedAt"]);

function sameTurnItemStructure(previous: TurnItem, next: TurnItem): boolean {
  if (previous === next) return true;
  if (
    previous.id !== next.id ||
    previous.type !== next.type ||
    (previous.type !== "assistant_message" && previous.type !== "reasoning")
  ) {
    return false;
  }
  return sameObjectIgnoringKeys(previous, next, STREAMED_TEXT_IGNORED_KEYS);
}

function sameMessageStructure(
  previous: OrchestrationV2ConversationMessage,
  next: OrchestrationV2ConversationMessage,
): boolean {
  if (previous === next) return true;
  if (!previous.streaming || !next.streaming || previous.id !== next.id) return false;
  return sameObjectIgnoringKeys(previous, next, STREAMED_TEXT_IGNORED_KEYS);
}

function sameProjectionArray<T>(
  previous: ReadonlyArray<T>,
  next: ReadonlyArray<T>,
  same: (previous: T, next: T) => boolean,
): boolean {
  if (previous === next) return true;
  if (previous.length !== next.length) return false;
  const replacedIndex = getProjectionArrayReplacementIndex(previous, next);
  if (replacedIndex !== undefined) {
    const before = previous[replacedIndex];
    const after = next[replacedIndex];
    return before !== undefined && after !== undefined && same(before, after);
  }
  return previous.every((item, index) => same(item, next[index]!));
}

function sameVisibleTurnItemStructure(before: VisibleTurnItem, after: VisibleTurnItem): boolean {
  return (
    before === after ||
    (before.position === after.position &&
      before.visibility === after.visibility &&
      before.sourceThreadId === after.sourceThreadId &&
      before.sourceItemId === after.sourceItemId &&
      sameTurnItemStructure(before.item, after.item))
  );
}

function isStreamingTextItem(visibleItem: VisibleTurnItem): boolean {
  return (
    (visibleItem.item.type === "assistant_message" || visibleItem.item.type === "reasoning") &&
    visibleItem.item.streaming
  );
}

/** Whether `next` only streams more text into assistant or reasoning items that were already streaming. */
function sameApartFromStreamedText(
  previous: OrchestrationV2ThreadProjection["visibleTurnItems"],
  next: OrchestrationV2ThreadProjection["visibleTurnItems"],
): boolean {
  return sameProjectionArray(
    previous,
    next,
    (before, after) =>
      before === after ||
      (isStreamingTextItem(before) &&
        isStreamingTextItem(after) &&
        sameVisibleTurnItemStructure(before, after)),
  );
}

/**
 * Whether GOAT Bot's timeline reads nothing from this streamed text change but the reply's own
 * text, which its row reads live. A reply's first words or a blank turn add or remove its row and
 * answer the reading indicator; a task's reply is quoted by the activity footer; a reply without a
 * start time is dated by `updatedAt`, which streaming moves. Reasoning text is never shown.
 */
function quietForGoatBot(before: VisibleTurnItem, after: VisibleTurnItem): boolean {
  if (before.item.type !== "assistant_message" || after.item.type !== "assistant_message") {
    return true;
  }
  const beforeHidden =
    before.item.text.trim() === "" || couldBeBotNoReplyPlaceholderPrefix(before.item.text);
  const afterHidden =
    after.item.text.trim() === "" || couldBeBotNoReplyPlaceholderPrefix(after.item.text);
  return (
    beforeHidden === afterHidden &&
    after.item.startedAt !== null &&
    after.item.channel?.taskId === undefined
  );
}

/** sameApartFromStreamedText, for the text GOAT Bot's timeline does not read (quietForGoatBot). */
function sameApartFromGoatBotStreamedText(
  previous: OrchestrationV2ThreadProjection["visibleTurnItems"],
  next: OrchestrationV2ThreadProjection["visibleTurnItems"],
): boolean {
  return sameProjectionArray(
    previous,
    next,
    (before, after) =>
      before === after ||
      (isStreamingTextItem(before) &&
        isStreamingTextItem(after) &&
        sameVisibleTurnItemStructure(before, after) &&
        quietForGoatBot(before, after)),
  );
}

/**
 * Holds visible turn items while only text GOAT Bot's timeline does not read streams in, so the
 * timeline is built again on structure; a streaming reply's row reads its text through
 * assistantMessageTextAtom. Each condition compares consecutive inputs for equality, so the held
 * value relates to the newest input the same way.
 */
export function createGoatBotTimelineHold(): (
  next: OrchestrationV2ThreadProjection["visibleTurnItems"],
) => OrchestrationV2ThreadProjection["visibleTurnItems"] {
  let previousInput = EMPTY_VISIBLE_TURN_ITEMS;
  let previous = EMPTY_VISIBLE_TURN_ITEMS;
  return (next) => {
    if (!sameApartFromGoatBotStreamedText(previousInput, next)) previous = next;
    previousInput = next;
    return previous;
  };
}

/**
 * Whether `previous` and `next` have the same ThreadStructure: they differ
 * only by text streamed into existing assistant and reasoning items or by a
 * visit mark. The same items exist, with the same status, and every other
 * field is unchanged.
 */
export function sameThreadStructure(
  previous: OrchestrationV2ThreadProjection,
  next: OrchestrationV2ThreadProjection,
): boolean {
  if (previous === next) return true;
  for (const key of Object.keys(next) as Array<keyof OrchestrationV2ThreadProjection>) {
    if (
      key === "thread" ||
      key === "messages" ||
      key === "turnItems" ||
      key === "visibleTurnItems" ||
      key === "updatedAt"
    ) {
      continue;
    }
    if (previous[key] !== next[key]) return false;
  }
  if (
    previous.thread !== next.thread &&
    !sameObjectIgnoringKeys(previous.thread, next.thread, THREAD_STRUCTURE_IGNORED_KEYS)
  ) {
    return false;
  }
  return (
    sameProjectionArray(previous.messages, next.messages, sameMessageStructure) &&
    sameProjectionArray(previous.turnItems, next.turnItems, sameTurnItemStructure) &&
    sameProjectionArray(
      previous.visibleTurnItems,
      next.visibleTurnItems,
      sameVisibleTurnItemStructure,
    )
  );
}

export function createEnvironmentThreadDetailAtoms<E>(
  threadStateAtom: (
    environmentId: ScopedThreadRef["environmentId"],
    threadId: ScopedThreadRef["threadId"],
  ) => Atom.Atom<AsyncResult.AsyncResult<EnvironmentThreadState, E>>,
) {
  const threadStateValueAtomFamily = Atom.family((key: string) => {
    const ref = parseThreadKey(key);
    return Atom.make((get) =>
      Option.getOrElse(
        AsyncResult.value(get(threadStateAtom(ref.environmentId, ref.threadId))),
        () => EMPTY_ENVIRONMENT_THREAD_STATE,
      ),
    ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-state-value:${key}`));
  });

  const threadAtomFamily = Atom.family((key: string) => {
    const ref = parseThreadKey(key);
    let previousProjection: OrchestrationV2ThreadProjection | null = null;
    let previousValue: EnvironmentThread | null = null;
    return Atom.make((get) => {
      const projection = Option.getOrNull(get(threadStateValueAtomFamily(key)).data);
      if (projection === previousProjection) return previousValue;
      previousProjection = projection;
      previousValue = projection === null ? null : { environmentId: ref.environmentId, projection };
      return previousValue;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread:${key}`));
  });

  // Streamed assistant and reasoning text replaces an item several times a
  // second. Readers of the thread's structure (runs, requests, which items
  // exist and their status) keep the previous value through those updates.
  const quietThreadAtomFamily = Atom.family((key: string) => {
    let previousProjection: OrchestrationV2ThreadProjection | null = null;
    let previous: EnvironmentThreadStructure | null = null;
    return Atom.make((get) => {
      const next = get(threadAtomFamily(key));
      if (next === null) {
        previousProjection = null;
        previous = null;
      } else if (
        previousProjection === null ||
        !sameThreadStructure(previousProjection, next.projection)
      ) {
        previous = {
          environmentId: next.environmentId,
          projection: toThreadStructure(next.projection),
        };
      }
      // Comparing the latest projection lets consecutive replacements bypass history scans.
      previousProjection = next?.projection ?? null;
      return previous;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-quiet-thread:${key}`));
  });

  // Read from the structure so streamed text does not rescan runs and turn items.
  const usageLimitNoticeRowsAtomFamily = Atom.family((key: string) => {
    let previous: EnvironmentThreadStructure | null = null;
    let value: UsageLimitNoticeRows | null = null;
    return Atom.make((get) => {
      const thread = get(quietThreadAtomFamily(key));
      if (thread !== previous) {
        previous = thread;
        value = thread === null ? null : deriveUsageLimitNoticeRows(thread.projection);
      }
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-usage-limit-notice:${key}`));
  });

  // Weak per-array last-index map so non-tail text atoms resolve in O(1) without retaining
  // any array references across unmounts (critical on Hermes) or sharing state across registries.
  const visibleTurnItemIndexCache = new WeakMap<
    OrchestrationV2ThreadProjection["visibleTurnItems"],
    Map<string, number>
  >();

  const carryVisibleTurnItemIndex = (
    previous: OrchestrationV2ThreadProjection["visibleTurnItems"],
    next: OrchestrationV2ThreadProjection["visibleTurnItems"],
  ): void => {
    if (previous === next) return;
    const cached = visibleTurnItemIndexCache.get(previous);
    if (cached === undefined) return;
    const replacedIndex = getProjectionArrayReplacementIndex(previous, next);
    if (replacedIndex === undefined) return;
    const prevRow = previous[replacedIndex];
    const nextRow = next[replacedIndex];
    if (
      prevRow !== undefined &&
      nextRow !== undefined &&
      prevRow.sourceThreadId === nextRow.sourceThreadId &&
      prevRow.item.id === nextRow.item.id
    ) {
      visibleTurnItemIndexCache.set(next, cached);
    }
  };

  const lookupVisibleTurnItem = (
    rows: OrchestrationV2ThreadProjection["visibleTurnItems"],
    compositeKey: string,
    sourceThreadId: string,
    itemId: string,
  ): VisibleTurnItem | undefined => {
    const length = rows.length;
    if (length === 0) return undefined;
    const cached = visibleTurnItemIndexCache.get(rows);
    if (cached !== undefined) {
      const idx = cached.get(compositeKey);
      return idx === undefined ? undefined : rows[idx];
    }
    // Tail probe: guaranteed to be the last occurrence (exact findLast semantics) without
    // scanning earlier rows when only the newest streaming row is observed.
    const tailRow = rows[length - 1];
    if (
      tailRow !== undefined &&
      tailRow.item.id === itemId &&
      tailRow.sourceThreadId === sourceThreadId
    ) {
      return tailRow;
    }
    const built = new Map<string, number>();
    for (let i = 0; i < length; i += 1) {
      const row = rows[i];
      if (row !== undefined) {
        built.set(`${row.sourceThreadId}\u0000${row.item.id}`, i);
      }
    }
    visibleTurnItemIndexCache.set(rows, built);
    const idx = built.get(compositeKey);
    return idx === undefined ? undefined : rows[idx];
  };

  // Presentation only: the projection keeps every row for other readers.
  const visibleTurnItemsAtomFamily = Atom.family((key: string) => {
    const projectQuestionHistory = createQuestionHistoryProjector();
    let previousRows: OrchestrationV2ThreadProjection["visibleTurnItems"] | null = null;
    let previousNotice: UsageLimitNoticeRows | null = null;
    let previous = EMPTY_VISIBLE_TURN_ITEMS;
    return Atom.make((get): OrchestrationV2ThreadProjection["visibleTurnItems"] => {
      const projection = Option.getOrNull(get(threadStateValueAtomFamily(key)).data);
      if (projection === null) return EMPTY_VISIBLE_TURN_ITEMS;
      const rows = projectQuestionHistory(projection);
      const notice = get(usageLimitNoticeRowsAtomFamily(key));
      if (rows !== previousRows || notice !== previousNotice) {
        const next = withoutUsageLimitNoticeRows(rows, notice);
        carryVisibleTurnItemIndex(previous, next);
        previousRows = rows;
        previousNotice = notice;
        previous = next;
      }
      return previous;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-visible-turn-items:${key}`));
  });

  const quietVisibleTurnItemsAtomFamily = Atom.family((key: string) => {
    const projectQuestionHistory = createQuestionHistoryProjector<ThreadStructureVisibleTurnItem>();
    return Atom.make((get) => {
      const thread = get(quietThreadAtomFamily(key));
      return thread === null
        ? EMPTY_THREAD_STRUCTURE_TURN_ITEMS
        : projectQuestionHistory(thread.projection);
    }).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-quiet-thread-visible-turn-items:${key}`),
    );
  });

  // Holds while only streamed assistant or reasoning text moves, so the timeline re-renders on structure;
  // each streaming row reads its text through assistantMessageTextAtom / reasoningTextAtom.
  const timelineVisibleTurnItemsAtomFamily = Atom.family((key: string) => {
    let previousInput = EMPTY_VISIBLE_TURN_ITEMS;
    let previous = EMPTY_VISIBLE_TURN_ITEMS;
    return Atom.make((get) => {
      const next = get(visibleTurnItemsAtomFamily(key));
      // The held value differs from the latest input only by streamed text, and that relation is
      // transitive, so comparing consecutive inputs decides the same while keeping their hint.
      if (!sameApartFromStreamedText(previousInput, next)) previous = next;
      previousInput = next;
      return previous;
    }).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-timeline-visible-turn-items:${key}`),
    );
  });

  // GOAT Bot's timeline holds through reply text it does not read (createGoatBotTimelineHold).
  const goatBotTimelineVisibleTurnItemsAtomFamily = Atom.family((key: string) => {
    const hold = createGoatBotTimelineHold();
    return Atom.make((get) => hold(get(visibleTurnItemsAtomFamily(key)))).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-goat-bot-timeline-visible-turn-items:${key}`),
    );
  });

  const assistantMessageTextAtomFamily = Atom.family((key: string) => {
    const itemSeparator = key.lastIndexOf("\u0000");
    const sourceSeparator = key.lastIndexOf("\u0000", itemSeparator - 1);
    const thread = key.slice(0, sourceSeparator);
    const sourceThreadId = key.slice(sourceSeparator + 1, itemSeparator);
    const itemId = key.slice(itemSeparator + 1);
    const compositeKey = `${sourceThreadId}\u0000${itemId}`;
    return Atom.make((get) => {
      const item = lookupVisibleTurnItem(
        get(visibleTurnItemsAtomFamily(thread)),
        compositeKey,
        sourceThreadId,
        itemId,
      )?.item;
      return item?.type === "assistant_message" ? item.text : null;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-assistant-message-text:${key}`));
  });

  const reasoningTextAtomFamily = Atom.family((key: string) => {
    const itemSeparator = key.lastIndexOf("\u0000");
    const sourceSeparator = key.lastIndexOf("\u0000", itemSeparator - 1);
    const thread = key.slice(0, sourceSeparator);
    const sourceThreadId = key.slice(sourceSeparator + 1, itemSeparator);
    const itemId = key.slice(itemSeparator + 1);
    const compositeKey = `${sourceThreadId}\u0000${itemId}`;
    return Atom.make((get) => {
      const item = lookupVisibleTurnItem(
        get(visibleTurnItemsAtomFamily(thread)),
        compositeKey,
        sourceThreadId,
        itemId,
      )?.item;
      return item?.type === "reasoning" ? item.text : null;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-reasoning-text:${key}`));
  });

  const queueWorkflowAtomFamily = Atom.family((key: string) => {
    let previous: Pick<
      ThreadStructure,
      "thread" | "runs" | "messages" | "providerThreads" | "providerSessions" | "providerTurns"
    > | null = null;
    let value: ThreadQueueWorkflowState | null = null;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        value = null;
      } else if (
        previous === null ||
        projection.thread !== previous.thread ||
        projection.runs !== previous.runs ||
        projection.messages !== previous.messages ||
        projection.providerThreads !== previous.providerThreads ||
        projection.providerSessions !== previous.providerSessions ||
        projection.providerTurns !== previous.providerTurns
      ) {
        const next = deriveThreadQueueWorkflowState(projection);
        if (value === null || !queueWorkflowStatesEqual(value, next)) value = next;
        const { thread, runs, messages, providerThreads, providerSessions, providerTurns } =
          projection;
        previous = { thread, runs, messages, providerThreads, providerSessions, providerTurns };
      }
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-queue:${key}`));
  });
  const runStopAtomFamily = Atom.family((key: string) => {
    let previous: Pick<
      ThreadStructure,
      "runs" | "turnItems" | "providerThreads" | "providerSessions"
    > | null = null;
    let stop: RunStopPresentation | null = null;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        stop = null;
      } else if (
        projection.runs !== previous?.runs ||
        projection.turnItems !== previous?.turnItems ||
        projection.providerThreads !== previous?.providerThreads ||
        projection.providerSessions !== previous?.providerSessions
      ) {
        const { runs, turnItems, providerThreads, providerSessions } = projection;
        previous = { runs, turnItems, providerThreads, providerSessions };
        const next = presentRunStop(previous);
        if (
          next?.state !== stop?.state ||
          next?.runId !== stop?.runId ||
          next?.requestedAt !== stop?.requestedAt ||
          next?.background !== stop?.background ||
          next?.cloud !== stop?.cloud ||
          next?.forceStopSupported !== stop?.forceStopSupported
        )
          stop = next;
      }
      return stop;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-run-stop:${key}`));
  });
  const startHoldAtomFamily = Atom.family((key: string) => {
    let previousRuns: OrchestrationV2ThreadProjection["runs"] | null = null;
    let hold: RunStartHoldPresentation | null = null;
    return Atom.make((get) => {
      const runs = get(quietThreadAtomFamily(key))?.projection.runs ?? null;
      if (runs !== previousRuns) {
        previousRuns = runs;
        const next = runs === null ? null : presentRunStartHold(runs);
        if (next?.runId !== hold?.runId || next?.description !== hold?.description) hold = next;
      }
      return hold;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-start-hold:${key}`));
  });
  const queuedCountAtomFamily = Atom.family((key: string) => {
    let previous: Pick<ThreadStructure, "runs" | "messages"> | null = null;
    let count = 0;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        count = 0;
      } else if (projection.runs !== previous?.runs || projection.messages !== previous?.messages) {
        const { runs, messages } = projection;
        previous = { runs, messages };
        count = getUserQueuedThreadRuns(previous).length;
      }
      return count;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-queue-count:${key}`));
  });

  const turnSubagentsEqual = (
    a: ThreadTurnSubagents | null,
    b: ThreadTurnSubagents | null,
  ): boolean => {
    if (a === b) return true;
    if (a === null || b === null) return false;
    if (
      a.runId !== b.runId ||
      a.liveCount !== b.liveCount ||
      a.settledCount !== b.settledCount ||
      a.subagents.length !== b.subagents.length
    ) {
      return false;
    }
    for (let i = 0; i < a.subagents.length; i += 1) {
      const left = a.subagents[i];
      const right = b.subagents[i];
      if (left === undefined || right === undefined) return false;
      if (
        left.id !== right.id ||
        left.status !== right.status ||
        left.title !== right.title ||
        left.role !== right.role ||
        left.childThreadId !== right.childThreadId ||
        left.completedAt !== right.completedAt ||
        left.startedAt !== right.startedAt ||
        left.result !== right.result ||
        left.progress !== right.progress
      ) {
        return false;
      }
    }
    return true;
  };

  const turnSubagentsAtomFamily = Atom.family((key: string) => {
    let previous: Pick<ThreadStructure, "runs" | "subagents"> | null = null;
    let value: ThreadTurnSubagents | null = null;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        value = null;
      } else if (
        projection.runs !== previous?.runs ||
        projection.subagents !== previous?.subagents
      ) {
        const { runs, subagents } = projection;
        previous = { runs, subagents };
        const next = deriveThreadTurnSubagents(previous);
        if (!turnSubagentsEqual(value, next)) {
          value = next;
        }
      }
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-turn-subagents:${key}`));
  });

  const checkpointSummariesAtomFamily = Atom.family((key: string) => {
    let previous: Pick<ThreadStructure, "checkpoints" | "messages"> | null = null;
    let value = EMPTY_CHECKPOINT_SUMMARIES;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        value = EMPTY_CHECKPOINT_SUMMARIES;
      } else if (
        projection.checkpoints !== previous?.checkpoints ||
        projection.messages !== previous?.messages
      ) {
        const { checkpoints, messages } = projection;
        const next = deriveThreadCheckpointSummaries({ checkpoints, messages });
        // The same checkpoints give the same summaries; messages only pick each assistant message.
        if (
          checkpoints !== previous?.checkpoints ||
          next.some(
            (summary, index) => summary.assistantMessageId !== value[index]?.assistantMessageId,
          )
        )
          value = next;
        previous = { checkpoints, messages };
      }
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-checkpoint-summaries:${key}`));
  });

  const lastVisitedAtAtomFamily = Atom.family((key: string) =>
    Atom.make(
      (get) =>
        Option.getOrNull(get(threadStateValueAtomFamily(key)).data)?.thread.lastVisitedAt ?? null,
    ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-last-visited:${key}`)),
  );
  const updatedAtAtomFamily = Atom.family((key: string) =>
    Atom.make(
      (get) => Option.getOrNull(get(threadStateValueAtomFamily(key)).data)?.updatedAt ?? null,
    ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-updated-at:${key}`)),
  );
  const worktreePathAtomFamily = Atom.family((key: string) =>
    Atom.make(
      (get) =>
        Option.getOrNull(get(threadStateValueAtomFamily(key)).data)?.thread.worktreePath ?? null,
    ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-worktree:${key}`)),
  );
  const pendingRequestsAtomFamily = Atom.family((key: string) => {
    let previous: Pick<ThreadStructure, "runtimeRequests" | "turnItems"> | null = null;
    let value: PendingThreadRequests | null = null;
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      if (projection === null) {
        previous = null;
        value = null;
        return value;
      }
      const runtimeRequests = projection.runtimeRequests.filter(
        (request) => request.status === "pending",
      );
      const ids = new Set(runtimeRequests.map((request) => request.id));
      const turnItems =
        ids.size === 0
          ? []
          : projection.turnItems.filter(
              (item) =>
                (item.type === "approval_request" || item.type === "user_input_request") &&
                ids.has(item.requestId),
            );
      if (
        previous === null ||
        !arrayElementsEqual(previous.runtimeRequests, runtimeRequests) ||
        !arrayElementsEqual(previous.turnItems, turnItems)
      ) {
        previous = { runtimeRequests, turnItems };
        value = derivePendingThreadRequests(previous);
      }
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-pending-requests:${key}`));
  });
  /** Open approval handoffs among the loaded items; a bounded snapshot can miss older ones. */
  const pendingHandoffsAtomFamily = Atom.family((key: string) => {
    let value: ReadonlyArray<Handoff> = [];
    return Atom.make((get) => {
      const projection = get(quietThreadAtomFamily(key))?.projection ?? null;
      const next = (projection?.turnItems ?? []).flatMap((item) =>
        item.type === "human_handoff" &&
        item.handoff.kind === "approval" &&
        isHandoffPending(item.handoff.state)
          ? [item.handoff]
          : [],
      );
      if (!arrayElementsEqual(value, next)) value = next;
      return value;
    }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-pending-handoffs:${key}`));
  });

  const statusAtomFamily = Atom.family((key: string) =>
    Atom.make((get) => get(threadStateValueAtomFamily(key)).status).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-status:${key}`),
    ),
  );
  const sequenceAtomFamily = Atom.family((key: string) =>
    Atom.make((get) => get(threadStateValueAtomFamily(key)).sequence).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-sequence:${key}`),
    ),
  );
  const errorAtomFamily = Atom.family((key: string) =>
    Atom.make((get) => Option.getOrNull(get(threadStateValueAtomFamily(key)).error)).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-error:${key}`),
    ),
  );
  const historyAtomFamily = Atom.family((key: string) =>
    Atom.make((get) => get(threadStateValueAtomFamily(key)).history).pipe(
      Atom.setIdleTTL(0),
      Atom.withLabel(`environment-thread-history:${key}`),
    ),
  );

  const workspaceMutationIdAtomFamily = Atom.family((key: string) =>
    Atom.make((get) =>
      deriveWorkspaceMutationId(
        get(quietVisibleTurnItemsAtomFamily(key)),
        get(checkpointSummariesAtomFamily(key)).at(-1)?.completedAt ?? null,
      ),
    ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-workspace-mutation-id:${key}`)),
  );

  return {
    worktreePathAtom: (ref: ScopedThreadRef) => worktreePathAtomFamily(threadKey(ref)),
    workspaceMutationIdAtom: (ref: ScopedThreadRef) =>
      workspaceMutationIdAtomFamily(threadKey(ref)),
    updatedAtAtom: (ref: ScopedThreadRef) => updatedAtAtomFamily(threadKey(ref)),
    lastVisitedAtAtom: (ref: ScopedThreadRef) => lastVisitedAtAtomFamily(threadKey(ref)),
    pendingRequestsAtom: (ref: ScopedThreadRef) => pendingRequestsAtomFamily(threadKey(ref)),
    pendingHandoffsAtom: (ref: ScopedThreadRef) => pendingHandoffsAtomFamily(threadKey(ref)),
    queueWorkflowAtom: (ref: ScopedThreadRef) => queueWorkflowAtomFamily(threadKey(ref)),
    queuedCountAtom: (ref: ScopedThreadRef) => queuedCountAtomFamily(threadKey(ref)),
    runStopAtom: (ref: ScopedThreadRef) => runStopAtomFamily(threadKey(ref)),
    startHoldAtom: (ref: ScopedThreadRef) => startHoldAtomFamily(threadKey(ref)),
    turnSubagentsAtom: (ref: ScopedThreadRef) => turnSubagentsAtomFamily(threadKey(ref)),
    checkpointSummariesAtom: (ref: ScopedThreadRef) =>
      checkpointSummariesAtomFamily(threadKey(ref)),
    stateAtom: (ref: ScopedThreadRef) => threadStateValueAtomFamily(threadKey(ref)),
    threadAtom: (ref: ScopedThreadRef) => threadAtomFamily(threadKey(ref)),
    quietThreadAtom: (ref: ScopedThreadRef) => quietThreadAtomFamily(threadKey(ref)),
    visibleTurnItemsAtom: (ref: ScopedThreadRef) => visibleTurnItemsAtomFamily(threadKey(ref)),
    quietVisibleTurnItemsAtom: (ref: ScopedThreadRef) =>
      quietVisibleTurnItemsAtomFamily(threadKey(ref)),
    timelineVisibleTurnItemsAtom: (ref: ScopedThreadRef) =>
      timelineVisibleTurnItemsAtomFamily(threadKey(ref)),
    goatBotTimelineVisibleTurnItemsAtom: (ref: ScopedThreadRef) =>
      goatBotTimelineVisibleTurnItemsAtomFamily(threadKey(ref)),
    assistantMessageTextAtom: (ref: ScopedThreadRef, sourceThreadId: string, itemId: string) =>
      assistantMessageTextAtomFamily(`${threadKey(ref)}\u0000${sourceThreadId}\u0000${itemId}`),
    reasoningTextAtom: (ref: ScopedThreadRef, sourceThreadId: string, itemId: string) =>
      reasoningTextAtomFamily(`${threadKey(ref)}\u0000${sourceThreadId}\u0000${itemId}`),
    statusAtom: (ref: ScopedThreadRef) => statusAtomFamily(threadKey(ref)),
    sequenceAtom: (ref: ScopedThreadRef) => sequenceAtomFamily(threadKey(ref)),
    errorAtom: (ref: ScopedThreadRef) => errorAtomFamily(threadKey(ref)),
    historyAtom: (ref: ScopedThreadRef) => historyAtomFamily(threadKey(ref)),
  };
}
