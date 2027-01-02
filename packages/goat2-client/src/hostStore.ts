// Parity-Pair: crates/goat2-client-core/src/feed_projection/replay_gap.rs
// Parity-Pair: crates/goat2-client-core/src/steer_order.rs
import type {
  BotProfile, CardCursor, ClientFrame, Fold, FoldedTurnDigest, HostFrame, LogLine, ProactiveStatusSnapshot, ReplayGap, ThreadCard,
  ThreadCursor, TurnItem, ContentStreamKind, ThreadTokenUsageSnapshot, NativeAgentSummary,
  LiveWorkItem, PromptSuggestion, ThreadLiveWork,
} from "@goat2/contracts-rs";
import { endingWorkAfter, endingWorkWithLine } from "./endingWork.ts";
import { MAX_LIVE_THREAD_LINES, trimLiveLines } from "./liveLineWindow.ts";
import { botResultWatermarkSeed, visibleBotCard, type BotResultWatermarkSeed } from "./botNotifyDedup.ts";
import { nextEventLogId, readThroughSeq, rereadScrubbedThread, resetThreadView } from "./hostStoreVault.ts";
import {
  advanceReplayGap,
  appendStream as sharedAppendStream,
  applyTextAppendUpdate,
  finishToolOutputMap,
  foldedTurnReadPage,
  hasCompletedItem,
  isToolOutputKind,
  keepTail as sharedKeepTail,
  mergeLines,
  mergeReplayGap,
  newestRunId,
  newestSeqGapBefore,
  nextFoldedTurnBefore,
  outputPersisted,
  recordResolvedGapBefore,
  reopenedNative,
  type FoldPage,
  type ToolOutputKind,
} from "./threadSync.ts";
import { cardsSettled, isEndedCardStatus, isStaleCardUpdate, removeRemoteFromCardCursor, sameCardValue } from "./cardSync.ts";
import { COMMAND_OUTPUT_TAIL_UTF16, type BotWorkRow, type InheritedHistory, type InheritedHistoryCursor, type InheritedHistorySegment } from "@goat2/contracts-rs";
import { presentFenced } from "./deriveThread.ts";
import { threadKey, threadKeyParts } from "./threadIdentity.ts";
import { itemSeenKey, withFirstSeen, type FirstSeen } from "@goat2/contracts-rs";

export {
  askAnswer,
  deriveThread,
  FENCED_TEXT,
  presentFenced,
  stoppedThread,
  streamingEntries,
  type DerivedThread,
  type StartingInput,
  type TranscriptAsk,
  type TranscriptBot,
  type TranscriptChild,
  type TranscriptEntry,
  type TranscriptUser,
  type TranscriptWork,
  type WorkStep,
} from "./deriveThread.ts";

export interface ThreadView {
  threadId: string;
  /** Current subscription id; frames from older subscriptions are dropped. */
  subId: string | null;
  caughtUp: boolean;
  cursor: ThreadCursor | null; eventLogId?: string | null | undefined;
  /** Set once a replay caught up: held lines show the log as it was at this seq or later (hostStoreVault.ts). */
  readThroughSeq?: number | undefined;
  lines: LogLine[];
  hasOlder: boolean;
  /** Child-local pages must be exhausted before sending an inherited cursor. */
  childHasOlder?: boolean;
  /** Pauses live checkpoint trimming once older history pages are loaded. */
  loadedOlder?: boolean;
  pageReqId: string | null;
  backfillReqId?: string | null | undefined;
  replayGap?: ReplayGap | null | undefined;
  pageBeforeSeq?: number | undefined;
  clearedGapBefores?: ReadonlyArray<number> | undefined;
  pageCursor?: InheritedHistoryCursor | undefined;
  pageError?: string | null;
  subscriptionError?: string | null;
  subscriptionErrorCode?: string | null;
  inherited?: InheritedHistoryState;
  inheritedStatus?: "idle" | "loading" | "complete" | "incomplete" | "error";
  /** Live text for unfinished items, by itemId (UTF-16 lengths match host offsets). */
  streaming: Record<string, string>;
  streamKinds: Record<string, ContentStreamKind>;
  /** Live running tool items keyed by item id; cleared on item.completed, run finish, reset, or ended card. */
  running: Record<string, TurnItem>;
  firstSeen?: FirstSeen | undefined;
  /** Monotonic count of accepted thread_reset frames (detects coalesced reset+replay with same cursor). */
  resetCount: number;
  usage: { usage: ThreadTokenUsageSnapshot; updatedAt: string } | null;
  promptSuggestion?: PromptSuggestion | null;
  liveWork?: ThreadLiveWork | null;
  endingWork?: ReadonlyArray<LiveWorkItem> | null;
  checkpointFold: Fold | null;
  /** Bot watermark state preserved across thread_reset checkpoint replays. */
  botResultSeed?: BotResultWatermarkSeed | undefined;
  nativeAgents?: NativeAgentSummary[] | undefined;
  nativeAgentsTruncated?: number | undefined;
  nativeAgentsFrom?: number | undefined;
  lastSettledTurnId?: string | undefined;
  replayRule?: number | undefined;
  foldedTurns?: readonly FoldedTurnDigest[] | undefined;
  foldPages?: Readonly<Record<string, FoldPage>> | undefined;
}

export type { InheritedHistoryCursor, InheritedHistorySegment };
export type InheritedHistoryPage = InheritedHistory;
export type InheritedHistoryState = InheritedHistory;

function inheritedStatus(page: InheritedHistory): NonNullable<ThreadView["inheritedStatus"]> {
  if (page.status === "incomplete") return "incomplete";
  return page.status === "resolved" && !page.nextCursor ? "complete" : "idle";
}

function mergeInherited(old: InheritedHistoryState | undefined, page: InheritedHistoryPage): InheritedHistoryState {
  const merged = new Map<string, InheritedHistorySegment>();
  for (const segment of [...page.segments, ...(old?.segments ?? [])]) {
    const key = JSON.stringify([segment.threadId, segment.epoch]);
    const previous = merged.get(key);
    merged.set(key, previous ? { ...segment, lines: mergeLines(previous.lines, segment.lines), contextLines: mergeLines(previous.contextLines, segment.contextLines) } : segment);
  }
  return { ...page, segments: [...merged.values()] };
}

export interface HostState {
  cardsSubId: string | null;
  cardsCaughtUp: boolean;
  /** Monotonic count of accepted cards_reset frames (detects coalesced reset+replay). */
  cardsResets?: number;
  /** Machines currently replaying cards after a machine-scoped cards_reset. */
  machinesReplaying?: readonly string[];
  cardCursor: CardCursor | null; cardEventLogId?: string | null | undefined;
  cards: Record<string, ThreadCard>;
  bots: Record<string, BotProfile>;
  botWork?: Readonly<Record<string, ReadonlyArray<BotWorkRow>>>;
  proactiveStatus?: ProactiveStatusSnapshot;
  threads: Record<string, ThreadView>;
  /** Live tool output kept outside ThreadView so deltas avoid timeline re-projection. */
  toolOutput: Record<string, Record<string, ToolOutput>>;
}

/** Live tool output; base is dropped UTF-16 prefix length, rev increments on full replacement. */
export interface ToolOutput {
  kind: ToolOutputKind;
  text: string;
  base?: number;
  rev?: number;
  /** Retained after item/run end when the log holds no persisted copy. */
  finishedRunId?: string;
}

export function finishToolOutput(state: HostState, threadId: string, runId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs) return state;
  const next = finishToolOutputMap(outputs, runId, itemId);
  if (next === outputs) return state;
  return { ...state, toolOutput: { ...state.toolOutput, [threadId]: next as Record<string, ToolOutput> } };
}

export function appendStream(
  held: { base: number; text: string } | null,
  frame: { offset: number; text: string; replace?: boolean | undefined },
): { base: number; text: string } | "same" | "resync" {
  return sharedAppendStream(held, frame);
}

export function keepTail(
  stream: { base: number; text: string },
  max: number,
): { base: number; text: string } {
  return sharedKeepTail(stream, max);
}

export {
  COMMAND_OUTPUT_TAIL_UTF16,
  cardsSettled,
  isEndedCardStatus,
  isToolOutputKind,
  mergeLines,
  type ToolOutputKind,
};

export const emptyState = (): HostState => ({
  cardsSubId: null, cardsCaughtUp: false, cardCursor: null, cards: {}, bots: {}, threads: {}, toolOutput: {},
});

export const emptyThread = (threadId: string, subId: string | null): ThreadView => ({
  threadId, subId, caughtUp: false, cursor: null, lines: [], hasOlder: false, childHasOlder: false, pageReqId: null, inheritedStatus: "idle",
  streaming: {}, streamKinds: {}, running: {}, resetCount: 0, usage: null, promptSuggestion: null, liveWork: null, checkpointFold: null,
});

export interface ApplyResult {
  state: HostState;
  outgoing: ClientFrame[];
}

function withThread(state: HostState, threadId: string, f: (t: ThreadView) => ThreadView): HostState {
  const cur = state.threads[threadId];
  if (!cur) return state;
  const next = f(cur);
  if (next === cur) return state;
  return { ...state, threads: { ...state.threads, [threadId]: next } };
}

function hasKeys(record: Record<string, unknown>): boolean {
  for (const _ in record) return true;
  return false;
}

function foldPageRun(view: ThreadView, reqId: string): string | null {
  for (const runId in view.foldPages) if (view.foldPages[runId]?.reqId === reqId) return runId;
  return null;
}

function withoutFoldPage(view: ThreadView, runId: string, loaded: boolean): ThreadView {
  const { [runId]: _done, ...pages } = view.foldPages ?? {};
  const foldedTurns = loaded ? view.foldedTurns?.filter((digest) => digest.runId !== runId) : view.foldedTurns;
  const next: ThreadView = { ...view, foldPages: hasKeys(pages) ? pages : undefined, foldedTurns: foldedTurns && foldedTurns.length > 0 ? foldedTurns : undefined };
  if (next.foldPages === undefined) delete next.foldPages;
  if (next.foldedTurns === undefined) delete next.foldedTurns;
  return next;
}

export function foldedTurnsToLoad(view: Pick<ThreadView, "foldedTurns" | "foldPages">): string[] {
  return (view.foldedTurns ?? []).filter((turn) => view.foldPages?.[turn.runId]?.reqId == null).map((turn) => turn.runId).reverse();
}

export function expandFoldedTurn(state: HostState, threadKey: string, runId: string, reqId: string): { readonly state: HostState; readonly frame: Extract<ClientFrame, { type: "read_page" }> } | null {
  const view = state.threads[threadKey];
  const digest = view?.foldedTurns?.find((turn) => turn.runId === runId);
  if (!view || !digest) return null;
  const held = view.foldPages?.[runId];
  if (held?.reqId != null) return null;
  const machine = state.cards[threadKey]?.machine;
  if (threadKeyParts(threadKey) && !machine) return null;
  const frame = foldedTurnReadPage({ threadKey, machine, digest, before: held?.before ?? digest.toSeq + 1, reqId });
  if (!frame) return null;
  const next = withThread(state, threadKey, (v) => ({ ...v, foldPages: { ...v.foldPages, [runId]: { reqId, base: reqId, before: frame.before } } }));
  return { state: next, frame };
}

function foldedTurnPage(state: HostState, frame: Extract<HostFrame, { type: "page" }>, runId: string): ApplyResult {
  const view = state.threads[frame.threadId];
  const digest = view?.foldedTurns?.find((turn) => turn.runId === runId);
  if (!view || !digest) return { state: withThread(state, frame.threadId, (v) => withoutFoldPage(v, runId, false)), outgoing: [] };
  const before = nextFoldedTurnBefore(digest, frame.lines, frame.hasMore);
  const merged = withThread(state, frame.threadId, (v) => ({ ...withoutFoldPage(v, runId, before === null), lines: mergeLines(v.lines, frame.lines), loadedOlder: true }));
  if (before === null) return { state: merged, outgoing: [] };
  const machine = state.cards[frame.threadId]?.machine;
  const base = view.foldPages?.[runId]?.base ?? frame.reqId;
  const next = foldedTurnReadPage({ threadKey: frame.threadId, machine, digest, before, reqId: `${base}:${before}` });
  if (!next) return { state: withThread(merged, frame.threadId, (v) => withoutFoldPage(v, runId, true)), outgoing: [] };
  return { state: withThread(merged, frame.threadId, (v) => ({ ...v, foldPages: { ...v.foldPages, [runId]: { reqId: next.reqId, base, before } } })), outgoing: [next] };
}

function windowedLines(v: ThreadView, appended: LogLine[]): Partial<ThreadView> & Pick<ThreadView, "lines"> {
  const { lines, trimmed } = trimLiveLines(appended);
  if (!trimmed) return { lines };
  // Trimmed lines still count for the bot result watermark: fold them into the seed in log order.
  const removed = appended.slice(0, appended.length - lines.length);
  const seed = v.botResultSeed !== undefined || removed.some((l) => l.type === "user.notified") ? botResultWatermarkSeed(v.botResultSeed, removed) : undefined;
  return {
    lines, hasOlder: true, childHasOlder: true,
    ...(v.replayGap && (lines[0]?.seq ?? 0) > v.replayGap.toSeq ? { replayGap: null } : {}),
    ...(seed !== undefined ? { botResultSeed: seed } : {}),
  };
}

export function releaseOlderLines(state: HostState, threadId: string): HostState {
  const view = state.threads[threadId];
  if (!view?.loadedOlder || view.pageReqId !== null || view.backfillReqId != null) return state;
  if (Object.values(view.foldPages ?? {}).some((page) => page.reqId != null)) return state;
  return withThread(state, threadId, (v) => ({ ...v, ...windowedLines(v, v.lines), loadedOlder: false }));
}

function newestRunStartedOf(lines: ReadonlyArray<LogLine>, fallback: string): string {
  return newestRunId(lines) ?? fallback;
}

// Late completions from an older run must not clear live streams when an engine reuses item ids.
function completesNewestRun(lines: ThreadView["lines"], runId: string): boolean {
  const newest = newestRunId(lines);
  return newest === null || newest === runId;
}

function cardPassedNewestRun(view: ThreadView, card: Pick<ThreadCard, "appliedSeq">): boolean {
  for (let i = view.lines.length - 1; i >= 0; i--) {
    const l = view.lines[i];
    if (l && l.type === "run.started") return card.appliedSeq >= l.seq;
  }
  return card.appliedSeq >= (view.lines.at(-1)?.seq ?? 0);
}

/** Clears transient live state for an ended run only when the card has applied the thread's newest run. */
export function clearEndedThreadTransient(state: HostState, threadId: string, card: Pick<ThreadCard, "appliedSeq">): HostState {
  const view = state.threads[threadId];
  if (view && !cardPassedNewestRun(view, card)) return state;
  let next = state;
  if (view) {
    const hasRunning = hasKeys(view.running);
    const hasStreaming = hasKeys(view.streaming);
    const hasStreamKinds = hasKeys(view.streamKinds);
    if (hasRunning || hasStreaming || hasStreamKinds) {
      let nextRunning = view.running;
      let runningChanged = false;
      if (hasRunning) {
        const kept: Record<string, TurnItem> = {};
        for (const id in view.running) {
          const item = view.running[id];
          if (!item) continue;
          if (reopenedNative(item, view.lines)) kept[id] = item;
          else runningChanged = true;
        }
        if (runningChanged) nextRunning = kept;
      }
      if (runningChanged || hasStreaming || hasStreamKinds) {
        next = {
          ...next,
          threads: {
            ...next.threads,
            [threadId]: {
              ...view,
              running: nextRunning,
              streaming: hasStreaming ? {} : view.streaming,
              streamKinds: hasStreamKinds ? {} : view.streamKinds,
            },
          },
        };
      }
    }
  }
  return finishToolOutput(next, threadId, (view && newestRunId(view.lines)) ?? "");
}

export function dropToolOutput(state: HostState, threadId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs || (itemId !== undefined && outputs[itemId] === undefined)) return state;
  const { [threadId]: _thread, ...rest } = state.toolOutput;
  if (itemId === undefined) return { ...state, toolOutput: rest };
  const { [itemId]: _item, ...items } = outputs;
  return { ...state, toolOutput: hasKeys(items) ? { ...rest, [threadId]: items } : rest };
}

export function isToolOutputFrame(state: HostState, frame: HostFrame): boolean {
  return frame.type === "text_append" &&
    (isToolOutputKind(frame.streamKind) || state.toolOutput[frame.threadId]?.[frame.itemId] !== undefined);
}

/** Apply one host frame; frames for non-current subscriptions are ignored. */
export function apply(state: HostState, frame: HostFrame): ApplyResult {
  const none = (s: HostState): ApplyResult => ({ state: s, outgoing: [] });
  if (frame.type !== "card_removed" && "threadId" in frame && "machine" in frame && frame.machine && typeof frame.threadId === "string" && !threadKeyParts(frame.threadId)) {
    frame = { ...frame, threadId: threadKey(frame.threadId, frame.machine) } as HostFrame;
  }
  const reread = rereadScrubbedThread(state, frame);
  if (reread) return reread;
  switch (frame.type) {
    case "cards_reset": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const cardsResets = (state.cardsResets ?? 0) + 1;
      if (frame.machine) {
        const nodeId = frame.machine.nodeId;
        // Zero-allocation fast path when this machine has no cards.
        let hasMachineCard = false;
        for (const id in state.cards) {
          if (state.cards[id]?.machine?.nodeId === nodeId) {
            hasMachineCard = true;
            break;
          }
        }
        let cards = state.cards;
        if (hasMachineCard) {
          const kept: Record<string, ThreadCard> = {};
          for (const id in state.cards) {
            const card = state.cards[id];
            if (card && card.machine?.nodeId !== nodeId) kept[id] = card;
          }
          cards = kept;
        }
        const cardCursor = removeRemoteFromCardCursor(state.cardCursor, nodeId);
        const machinesReplaying = [...(state.machinesReplaying ?? []).filter((id) => id !== nodeId), nodeId];
        return none({ ...state, cards, cardCursor, cardsResets, machinesReplaying });
      }
      return none({ ...state, cards: {}, bots: {}, botWork: {}, cardsCaughtUp: false, cardCursor: null, cardEventLogId: null, cardsResets, machinesReplaying: [] });
    }
    case "card_changed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const key = threadKey(frame.card.id, frame.card.machine);
      const prev = state.cards[key];
      if (isStaleCardUpdate(prev, frame.card)) return none(state);
      const presented = presentFenced(visibleBotCard(frame.card, prev));
      const nextCard = prev !== undefined && sameCardValue(prev, presented) ? prev : presented;
      if (prev === nextCard) {
        return none(isEndedCardStatus(nextCard.status) ? clearEndedThreadTransient(state, key, nextCard) : state);
      }
      const cards = { ...state.cards, [key]: nextCard };
      // needs_you keeps live items: approvals/asks occur mid-run and the host does not resend item_started.
      if (isEndedCardStatus(nextCard.status)) {
        return none(clearEndedThreadTransient({ ...state, cards }, key, nextCard));
      }
      return none({ ...state, cards });
    }
    case "card_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const key = threadKey(frame.threadId, frame.machine);
      if (state.cards[key] === undefined) return none(state);
      const { [key]: _gone, ...rest } = state.cards;
      return none({ ...state, cards: rest });
    }
    case "cards_caught_up":
      if (frame.subId !== state.cardsSubId) return none(state);
      // Preserve empty-array identity so card watchers do not re-scan on steady catch-ups.
      return none({ ...state, cardsCaughtUp: true, cardCursor: frame.cursor, cardEventLogId: nextEventLogId(state.cardEventLogId, frame.eventLogId), machinesReplaying: state.machinesReplaying?.length === 0 ? state.machinesReplaying : [] });
    case "bot_changed":
      if (frame.subId !== state.cardsSubId) return none(state);
      if (state.bots[frame.bot.botId] === frame.bot) return none(state);
      return none({ ...state, bots: { ...state.bots, [frame.bot.botId]: frame.bot } });
    case "bot_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      if (state.bots[frame.botId] === undefined) return none(state);
      const { [frame.botId]: _gone, ...rest } = state.bots;
      const { [frame.botId]: _goneWork, ...work } = state.botWork ?? {};
      return none({ ...state, bots: rest, ...(state.botWork ? { botWork: work } : {}) });
    }
    case "bot_work_changed":
      if (frame.subId !== state.cardsSubId) return none(state);
      return none({ ...state, botWork: { ...state.botWork, [frame.botId]: frame.rows } });
    case "proactive_changed":
      if (frame.subId !== state.cardsSubId) return none(state);
      return none({ ...state, proactiveStatus: frame.status });
    case "thread_reset":
      if (state.threads[frame.threadId]?.subId !== frame.subId) return none(state);
      return none(dropToolOutput(withThread(state, frame.threadId, (t) => ({ ...resetThreadView(t), ...(frame.reason === "thread_missing" ? { subscriptionError: "Thread not found." } : {}) })), frame.threadId));
    case "thread_event": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const line = frame.line;
      const lateFinish = line.type === "run.finished" && newestRunStartedOf(t.lines, line.runId) !== line.runId;
      const updated = withThread(state, frame.threadId, (v) => {
        const last = v.lines[v.lines.length - 1];
        const appended = !last || line.seq > last.seq ? [...v.lines, line] : mergeLines(v.lines, [line]);
        const reading = v.loadedOlder || v.pageReqId !== null || v.backfillReqId != null;
        const next: ThreadView = { ...v, ...(reading ? { lines: appended } : windowedLines(v, appended)) };
        if (next.endingWork) next.endingWork = endingWorkWithLine(next.endingWork, line) ?? null;
        if (line.type === "checkpoint") {
          if (v.lines.length === 0) { next.hasOlder = line.seq > 1; next.childHasOlder = line.seq > 1; }
          next.checkpointFold = line.fold;
          next.nativeAgents = line.fold.nativeAgents;
          next.nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
          next.nativeAgentsFrom = line.fold.nativeAgentsFrom;
          if (line.fold.lastSettledTurnId !== undefined) next.lastSettledTurnId = line.fold.lastSettledTurnId;
        }
        // Items are scoped by (runId, itemId) since engines may reuse item ids across runs.
        if (line.type === "item.completed") {
          const runningItem = next.running[line.item.id];
          if (runningItem !== undefined && (runningItem.runId ?? line.runId) === line.runId) {
            const { [line.item.id]: _started, ...rest } = next.running;
            next.running = rest;
          }
          if (next.streaming[line.item.id] !== undefined && completesNewestRun(next.lines, line.runId)) {
            const { [line.item.id]: _done, ...rest } = next.streaming;
            next.streaming = rest;
            if (next.streamKinds[line.item.id] !== undefined) {
              const { [line.item.id]: _kind, ...kinds } = next.streamKinds;
              next.streamKinds = kinds;
            }
          }
        }
        if (line.type === "run.finished") {
          if (hasKeys(next.running)) {
            let removed = false;
            const kept: Record<string, TurnItem> = {};
            for (const id in next.running) {
              const started = next.running[id];
              if (!started) continue;
              if (started.runId !== line.runId || reopenedNative(started, next.lines)) kept[id] = started;
              else removed = true;
            }
            if (removed) next.running = kept;
          }
          if (!lateFinish) {
            next.lastSettledTurnId = line.runId;
            if (hasKeys(next.streaming)) next.streaming = {};
            if (hasKeys(next.streamKinds)) next.streamKinds = {};
          }
        }
        return next;
      });
      // Keep live tool output when the completed line carries no persisted copy.
      if (line.type === "item.completed") {
        if (!completesNewestRun(updated.threads[frame.threadId]?.lines ?? [], line.runId)) return none(updated);
        return none(outputPersisted(line) ? dropToolOutput(updated, frame.threadId, line.item.id) : finishToolOutput(updated, frame.threadId, line.runId, line.item.id));
      }
      if (line.type === "run.finished" && !lateFinish) return none(finishToolOutput(updated, frame.threadId, line.runId));
      return none(updated);
    }
    case "thread_event_batch": {
      // Single-pass CoW fold equivalent to sequential thread_event frames.
      if (frame.lines.length === 0) return none(state);
      if (frame.lines.length === 1) {
        const only = frame.lines[0];
        return only === undefined ? none(state) : apply(state, { type: "thread_event", subId: frame.subId, threadId: frame.threadId, line: only });
      }
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const canTrim = !t.loadedOlder && t.pageReqId === null && t.backfillReqId == null;
      let lines: LogLine[] = [...t.lines];
      let hasOlder = t.hasOlder;
      let childHasOlder = t.childHasOlder;
      let replayGap = t.replayGap ?? null;
      let checkpointFold = t.checkpointFold;
      let nativeAgents = t.nativeAgents;
      let nativeAgentsTruncated = t.nativeAgentsTruncated;
      let nativeAgentsFrom = t.nativeAgentsFrom;
      let lastSettledTurnId = t.lastSettledTurnId;
      let botResultSeed = t.botResultSeed;
      let running = t.running;
      let runningOwned = false;
      let streaming = t.streaming;
      let streamingOwned = false;
      let streamKinds = t.streamKinds;
      let streamKindsOwned = false;
      let toolState = state;
      let endingWork = t.endingWork;

      for (const line of frame.lines) {
        endingWork = endingWorkWithLine(endingWork, line);
        const linesLenBefore = lines.length;
        const lateFinish = line.type === "run.finished" && newestRunStartedOf(lines, line.runId) !== line.runId;
        const last = lines[lines.length - 1];
        if (!last || line.seq > last.seq) {
          lines.push(line);
        } else {
          lines = mergeLines(lines, [line]);
        }
        if (canTrim && lines.length > MAX_LIVE_THREAD_LINES) {
          const windowed = trimLiveLines(lines);
          if (windowed.trimmed) {
            const removed = lines.slice(0, lines.length - windowed.lines.length);
            lines = windowed.lines;
            hasOlder = true;
            childHasOlder = true;
            if (replayGap !== null && (lines[0]?.seq ?? 0) > replayGap.toSeq) {
              replayGap = null;
            }
            if (botResultSeed !== undefined || removed.some((l) => l.type === "user.notified")) {
              botResultSeed = botResultWatermarkSeed(botResultSeed, removed);
            }
          }
        }
        if (line.type === "checkpoint") {
          if (linesLenBefore === 0) {
            hasOlder = line.seq > 1;
            childHasOlder = line.seq > 1;
          }
          checkpointFold = line.fold;
          nativeAgents = line.fold.nativeAgents;
          nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
          nativeAgentsFrom = line.fold.nativeAgentsFrom;
          lastSettledTurnId = line.fold.lastSettledTurnId ?? lastSettledTurnId;
        }
        if (line.type === "item.completed") {
          const runningItem = running[line.item.id];
          if (runningItem !== undefined && (runningItem.runId ?? line.runId) === line.runId) {
            if (!runningOwned) {
              running = { ...running };
              runningOwned = true;
            }
            delete running[line.item.id];
          }
          const completesNewest = completesNewestRun(lines, line.runId);
          if (streaming[line.item.id] !== undefined && completesNewest) {
            if (!streamingOwned) {
              streaming = { ...streaming };
              streamingOwned = true;
            }
            delete streaming[line.item.id];
            if (streamKinds[line.item.id] !== undefined) {
              if (!streamKindsOwned) {
                streamKinds = { ...streamKinds };
                streamKindsOwned = true;
              }
              delete streamKinds[line.item.id];
            }
          }
          if (completesNewest) {
            toolState = outputPersisted(line)
              ? dropToolOutput(toolState, frame.threadId, line.item.id)
              : finishToolOutput(toolState, frame.threadId, line.runId, line.item.id);
          }
        }
        if (line.type === "run.finished") {
          if (hasKeys(running)) {
            let removed = false;
            const kept: Record<string, TurnItem> = {};
            for (const id in running) {
              const started = running[id];
              if (!started) continue;
              if (started.runId !== line.runId || reopenedNative(started, lines)) kept[id] = started;
              else removed = true;
            }
            if (removed) {
              running = kept;
              runningOwned = true;
            }
          }
          if (!lateFinish) {
            lastSettledTurnId = line.runId;
            if (hasKeys(streaming)) {
              streaming = {};
              streamingOwned = true;
            }
            if (hasKeys(streamKinds)) {
              streamKinds = {};
              streamKindsOwned = true;
            }
            toolState = finishToolOutput(toolState, frame.threadId, line.runId);
          }
        }
      }

      const nextView: ThreadView = {
        ...t,
        lines,
        hasOlder,
        ...(childHasOlder !== undefined ? { childHasOlder } : {}),
        ...(replayGap !== null ? { replayGap } : t.replayGap !== undefined ? { replayGap: null } : {}),
        checkpointFold,
        ...(nativeAgents !== undefined || t.nativeAgents !== undefined ? { nativeAgents } : {}),
        ...(nativeAgentsTruncated !== undefined || t.nativeAgentsTruncated !== undefined ? { nativeAgentsTruncated } : {}),
        ...(nativeAgentsFrom !== undefined || t.nativeAgentsFrom !== undefined ? { nativeAgentsFrom } : {}),
        ...(lastSettledTurnId !== undefined ? { lastSettledTurnId } : {}),
        ...(botResultSeed !== undefined ? { botResultSeed } : {}),
        ...(endingWork !== undefined ? { endingWork } : {}),
        running,
        streaming,
        streamKinds,
      };
      return none({
        ...state,
        threads: { ...state.threads, [frame.threadId]: nextView },
        toolOutput: toolState.toolOutput,
      });
    }
    case "thread_caught_up": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const inherited = frame.inheritedHistory;
      return none(withThread(state, frame.threadId, (v) => {
        const folded = frame.foldedTurns !== undefined && frame.foldedTurns.length > 0 ? frame.foldedTurns : v.foldedTurns;
        const replayGap = mergeReplayGap(v.replayGap, frame.replayGap);
        const hasGap = replayGap !== null || newestSeqGapBefore(v.lines, folded, v.clearedGapBefores) !== null;
        return {
          ...v, caughtUp: true, subscriptionError: null, subscriptionErrorCode: null, cursor: frame.cursor, eventLogId: nextEventLogId(v.eventLogId, frame.eventLogId), readThroughSeq: readThroughSeq(v, frame.cursor.seq),
          childHasOlder: v.childHasOlder || hasGap || inherited?.status === "pending",
          hasOlder: v.hasOlder || hasGap || inherited?.status === "pending" || inherited?.nextCursor !== undefined,
          ...(replayGap !== null ? { replayGap } : { replayGap: null }),
          ...(inherited ? { inherited: mergeInherited(v.inherited, inherited), inheritedStatus: inheritedStatus(inherited) } : {}),
          nativeAgents: frame.nativeAgents ?? v.checkpointFold?.nativeAgents,
          nativeAgentsTruncated: frame.nativeAgentsTruncated ?? v.checkpointFold?.nativeAgentsTruncated,
          nativeAgentsFrom: frame.nativeAgentsFrom ?? v.checkpointFold?.nativeAgentsFrom,
          ...(frame.lastSettledTurnId !== undefined ? { lastSettledTurnId: frame.lastSettledTurnId } : {}),
          replayRule: frame.replayRule ?? 0,
          liveWork: null,
          endingWork: null,
          // Only fresh/reset replays fold; cursor resumes keep held digests.
          ...(frame.foldedTurns !== undefined && frame.foldedTurns.length > 0 ? { foldedTurns: frame.foldedTurns } : {}),
        };
      }));
    }
    case "page": {
      const t = state.threads[frame.threadId];
      if (!t) return none(state);
      const foldRun = foldPageRun(t, frame.reqId);
      if (foldRun !== null) return foldedTurnPage(state, frame, foldRun);
      if (t.pageReqId !== frame.reqId) return none(state);
      const inherited = frame.inheritedHistory;
      const prior = t.pageCursor;
      const next = inherited?.nextCursor;
      const stuck = prior !== undefined && next !== undefined && (
        next.v !== prior.v || next.threadId !== prior.threadId || next.epoch !== prior.epoch || next.lineageHash !== prior.lineageHash ||
        next.segment > prior.segment || (next.segment === prior.segment && next.through >= prior.through)
      );
      const held = t.inherited?.nextCursor;
      const keepHeld = !prior && held && (inherited?.status === "pending" || (next && held.lineageHash === next.lineageHash && held.threadId === next.threadId && held.epoch === next.epoch && (next.segment > held.segment || (next.segment === held.segment && next.through >= held.through))));
      const page = inherited && keepHeld ? { ...inherited, nextCursor: held } : inherited;
      return none(withThread(state, frame.threadId, (v) => {
        const merged = mergeLines(frame.lines, v.lines);
        const requestedBefore =
          prior === undefined
            ? (v.pageBeforeSeq ?? newestSeqGapBefore(v.lines, v.foldedTurns, v.clearedGapBefores) ?? undefined)
            : undefined;
        const clearedGapBefores = recordResolvedGapBefore(merged, requestedBefore, v.clearedGapBefores, frame.hasMore);
        // For an internal gap, hasMore can refer to lines we already hold below it.
        const internal = requestedBefore !== undefined && v.lines[0] !== undefined && requestedBefore > v.lines[0].seq;
        let replayGap = v.replayGap ?? null;
        if (replayGap !== null && prior === undefined) {
          if (requestedBefore === replayGap.toSeq + 1) {
            replayGap = advanceReplayGap(replayGap, frame.lines, frame.hasMore);
          } else if (
            (!frame.hasMore && !internal) ||
            (frame.lines[0] !== undefined && frame.lines[0].seq <= replayGap.fromSeq)
          ) {
            replayGap = null;
          }
        }
        const hasGap = replayGap !== null || newestSeqGapBefore(merged, v.foldedTurns, clearedGapBefores) !== null;
        const childStuck = !internal && prior === undefined && frame.hasMore && frame.lines.length === 0 && !hasGap;
        const childMore = hasGap || (!internal && !childStuck && frame.hasMore);
        return {
          ...v, lines: merged,
          replayGap,
          ...(clearedGapBefores !== undefined ? { clearedGapBefores } : {}),
          ...(page && !stuck ? { inherited: mergeInherited(v.inherited, page), inheritedStatus: inheritedStatus(page) } : stuck ? { inheritedStatus: "error" as const } : {}),
          childHasOlder: childMore || page?.status === "pending",
          hasOlder: stuck || childMore || page?.status === "pending" || page?.nextCursor !== undefined,
          loadedOlder: true, pageReqId: null, pageBeforeSeq: undefined, pageCursor: undefined, pageError: stuck || childStuck ? "History page did not advance." : null,
        };
      }));
    }
    case "history_backfill": {
      const t = state.threads[frame.threadId];
      if (!t || t.backfillReqId !== frame.reqId) return none(state);
      return none(withThread(state, frame.threadId, (v) => {
        const merged = mergeLines(frame.lines, v.lines);
        const replayGap = advanceReplayGap(v.replayGap, frame.lines, frame.hasMore, frame.nextBeforeSeq);
        const hasGap = replayGap !== null || newestSeqGapBefore(merged, v.foldedTurns, v.clearedGapBefores) !== null;
        return {
          ...v,
          lines: merged,
          replayGap,
          childHasOlder: hasGap || v.inherited?.status === "pending",
          hasOlder: hasGap || v.inherited?.status === "pending" || v.inherited?.nextCursor !== undefined,
          loadedOlder: true,
          backfillReqId: null,
          pageError: null,
        };
      }));
    }
    case "item_started": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      if (t.running[frame.item.id] === frame.item) return none(state);
      // Completed item in the same run wins over a late item_started replay.
      if (hasCompletedItem(t.lines, frame.item.id, frame.item.runId) && !reopenedNative(frame.item, t.lines)) return none(state);
      return none(withThread(state, frame.threadId, (v) => withFirstSeen(
        { ...v, running: { ...v.running, [frame.item.id]: frame.item } },
        itemSeenKey(frame.item.runId ?? newestRunId(v.lines), frame.item.id),
      )));
    }
    case "text_append": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const update = applyTextAppendUpdate(
        { lines: t.lines, streaming: t.streaming, streamKinds: t.streamKinds, toolOutput: state.toolOutput[frame.threadId] },
        frame,
      );
      if (update.kind === "noop") return none(state);
      if (update.kind === "resync") return { state, outgoing: [{ type: "resync_item", subId: frame.subId, itemId: frame.itemId }] };
      if (update.kind === "tool_output") {
        const value: ToolOutput = { ...update.value };
        return none({ ...state, toolOutput: { ...state.toolOutput, [frame.threadId]: { ...state.toolOutput[frame.threadId], [update.itemId]: value } } });
      }
      const nextStreamKinds = update.streamKindChanged ? { ...t.streamKinds, [update.itemId]: update.streamKind } : t.streamKinds;
      return none(withThread(state, frame.threadId, (v) => {
        const streamed = { ...v, streaming: { ...v.streaming, [update.itemId]: update.text }, streamKinds: nextStreamKinds };
        return update.isFirstDelta ? withFirstSeen(streamed, itemSeenKey(newestRunId(v.lines), update.itemId)) : streamed;
      }));
    }
    case "thread_usage": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, usage: { usage: frame.usage, updatedAt: frame.updatedAt } })));
    }
    case "prompt_suggestion": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, promptSuggestion: frame.suggestion })));
    }
    case "thread_live_work": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, liveWork: frame.work.items.length > 0 ? frame.work : null, endingWork: endingWorkAfter(v, frame.work) })));
    }
    case "terminal_output":
    case "terminal_exited":
    case "terminal_resized":
    case "terminal_status":
    case "terminal_resume":
    case "providers":
    case "inbox":
    case "attention":
    case "settings":
    case "projects":
    case "host_status":
    case "fleet":
      return none(state);
    case "ping":
      return { state, outgoing: [{ type: "pong", at: frame.at }] };
    case "error":
      // payload_too_large skips one oversized line without failing the subscription.
      if (frame.subId && frame.code !== "payload_too_large") {
        for (const id in state.threads) {
          const thread = state.threads[id];
          if (thread?.subId === frame.subId) return none(withThread(state, id, (v) => ({ ...v, subscriptionError: frame.message || frame.code, subscriptionErrorCode: frame.code, caughtUp: false })));
        }
      }
      if (frame.reqId) {
        for (const id in state.threads) {
          const thread = state.threads[id];
          const foldRun = thread ? foldPageRun(thread, frame.reqId) : null;
          if (thread && foldRun !== null) {
            const before = thread.foldPages?.[foldRun]?.before ?? 0;
            const base = thread.foldPages?.[foldRun]?.base ?? frame.reqId;
            return none(withThread(state, id, (v) => ({ ...v, foldPages: { ...v.foldPages, [foldRun]: { reqId: null, base, before, error: frame.message || frame.code } } })));
          }
          if (thread && thread.pageReqId === frame.reqId) {
            return none(withThread(state, id, (v) => ({ ...v, pageReqId: null, pageBeforeSeq: undefined, pageCursor: undefined, pageError: frame.message || frame.code, ...(v.inherited ? { inheritedStatus: "error" as const } : {}) })));
          }
          if (thread && thread.backfillReqId === frame.reqId) {
            return none(withThread(state, id, (v) => ({ ...v, backfillReqId: null, pageError: frame.message || frame.code })));
          }
        }
      }
      return none(state);
    default:
      return none(state);
  }
}
