// Parity-Pair: crates/goat2-client-core/src/feed_projection/replay_gap.rs
// Parity-Pair: crates/goat2-client-core/src/steer_order.rs
// Pure folds over host frames (docs/structure/30_wire.md, crates/goat2-contracts subscribe.rs + log.rs).
// No I/O here: HostClient feeds frames in and sends whatever `apply` asks for (resync_item).
import type {
  BotProfile, CardCursor, ClientFrame, Fold, FoldedTurnDigest, HostFrame, LogLine, ProactiveStatusSnapshot, ReplayGap, ThreadCard,
  ThreadCursor, TurnItem, ContentStreamKind, ThreadTokenUsageSnapshot, NativeAgentSummary,
  LiveWorkItem, PromptSuggestion, ThreadLiveWork,
} from "@goat2/contracts-rs";
import { endingWorkAfter, endingWorkWithLine } from "./endingWork.ts";
import { MAX_LIVE_THREAD_LINES, trimLiveLines } from "./liveLineWindow.ts";
import { botResultWatermarkSeed, visibleBotCard, type BotResultWatermarkSeed } from "./botNotifyDedup.ts";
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
  cursor: ThreadCursor | null;
  /** Finished log lines, ascending by seq, no duplicates. */
  lines: LogLine[];
  /** True when lines before the first one exist (replay started at a checkpoint). */
  hasOlder: boolean;
  /** Child-local pages must be exhausted before sending an inherited cursor. */
  childHasOlder?: boolean;
  /** True once older history pages were explicitly loaded into this view (pauses live checkpoint trimming so scroll-back is never undone). */
  loadedOlder?: boolean;
  /** reqId of the read_page in flight, if any; other page answers are stale. */
  pageReqId: string | null;
  /** reqId of the history_backfill in flight, if any; other backfill answers are stale. */
  backfillReqId?: string | null | undefined;
  /** Structured omitted range from an over-budget replay (`thread_caught_up.replayGap`). */
  replayGap?: ReplayGap | null | undefined;
  pageBeforeSeq?: number | undefined;
  clearedGapBefores?: ReadonlyArray<number> | undefined;
  pageCursor?: InheritedHistoryCursor | undefined;
  pageError?: string | null;
  subscriptionError?: string | null;
  subscriptionErrorCode?: string | null;
  /** Ancestry is independent of this thread's sequence and fold. */
  inherited?: InheritedHistoryState;
  inheritedStatus?: "idle" | "loading" | "complete" | "incomplete" | "error";
  /** Live text for unfinished items, by itemId (UTF-16 lengths match the host offsets). */
  streaming: Record<string, string>;
  /** What each unfinished item streams (text_append streamKind; the first delta fixes it, absent = assistant_text). */
  streamKinds: Record<string, ContentStreamKind>;
  /**
   * Tool items still running (HostFrame item_started, live only, never logged; P3-R). Keyed by item id, so a start the
   * host sends twice (snapshot + live, lane E review of ec28262) replaces itself. Dropped when the item's item.completed
   * line arrives, when its run finishes, on thread_reset, and when the card stops running (the host clears its own
   * set silently on interrupt / session drop).
   */
  running: Record<string, TurnItem>;
  /**
   * When each live row and each steer this client sent first showed (firstSeen.ts): the timeline keeps a steer below
   * what showed before it and above what showed after (steerOrder.ts). Live only, dropped with the view and on reset.
   */
  firstSeen?: FirstSeen | undefined;
  /**
   * How many thread_reset frames this view has taken (P3-A request). A reset and its replay can reach listeners in one
   * coalesced notification with the same epoch and cursor, so a controller that must drop state derived from the
   * pre-reset history watches this instead. Kept across the reset itself; 0 for a new view.
   */
  resetCount: number;
  /** Latest live token usage (thread_usage frame, not stored by the host); the card's contextUsage is the fallback. */
  usage: { usage: ThreadTokenUsageSnapshot; updatedAt: string } | null;
  /**
   * The host's next-prompt suggestion for this thread (prompt_suggestion frame, live only, never stored); null when it
   * has none. A reset drops it and the host sends the current one again after its replay.
   */
  promptSuggestion?: PromptSuggestion | null;
  /**
   * The native subagents and workflows that run now (thread_live_work frame, live only, never stored), also with no turn
   * running; null when none do. The host sends the current list after each thread_caught_up, and none when nothing runs.
   */
  liveWork?: ThreadLiveWork | null;
  /** Work that left `liveWork` and whose stored item is still to come (endingWork.ts). */
  endingWork?: ReadonlyArray<LiveWorkItem> | null;
  /** Fold restored from the latest checkpoint line, if the replay started there. */
  checkpointFold: Fold | null;
  /**
   * Bot threads: what the lines a thread_reset dropped showed about delivered results. The replay starts at a
   * checkpoint, which says nothing about results, so the run's closing words would otherwise show again.
   */
  botResultSeed?: BotResultWatermarkSeed | undefined;
  nativeAgents?: NativeAgentSummary[] | undefined;
  nativeAgentsTruncated?: number | undefined;
  nativeAgentsFrom?: number | undefined;
  /** The newest turn that finished: from its line, a checkpoint or thread_caught_up. Absent = none known. */
  lastSettledTurnId?: string | undefined;
  /** The host's replay rule from the last thread_caught_up (absent = 0, or lines restored from a cache saved before it
   * was kept). HostClient drops lines kept under another rule (G28). */
  replayRule?: number | undefined;
  /**
   * Settled turns the host's fresh replay sent without their work (thread_caught_up.foldedTurns, subscribe_thread
   * foldSettledTurns; Perf-R6a), oldest first. A turn leaves the list once expandFoldedTurn loaded its range. A cursor
   * resume sends none and keeps these; a reset or fresh replay starts without. Absent = nothing folded.
   */
  foldedTurns?: readonly FoldedTurnDigest[] | undefined;
  /** Folded turns being expanded, by runId (read_page pages kept apart from scroll-back's pageReqId). */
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
  /** Counts accepted cards_reset frames: a reset and its replay can reach a listener in one animation frame on the same
   * subscription, so readers that must know a reset happened (P5-N notifications) compare this. */
  cardsResets?: number;
  /** Machines whose cards a machine-scoped cards_reset dropped and the host is sending again (R-D): their cards are
   * missing only until the next cards_caught_up, which ends the replay (contracts subscribe.rs CardsReset). */
  machinesReplaying?: readonly string[];
  cardCursor: CardCursor | null;
  cards: Record<string, ThreadCard>;
  bots: Record<string, BotProfile>;
  /** Each bot's work rows from the host's work ledger (goat2_p7_host_events S5, `bot_work_changed` on the cards
   * subscription, sent again with every cards answer). Absent until the host sends any (a host without the ledger). */
  botWork?: Readonly<Record<string, ReadonlyArray<BotWorkRow>>>;
  /** Latest Proactive Bot status snapshot from `proactive_changed` on the cards subscription. */
  proactiveStatus?: ProactiveStatusSnapshot;
  threads: Record<string, ThreadView>;
  /**
   * Live output of unfinished tool items (text_append command_output / file_change_output), by threadId then itemId.
   * Kept out of ThreadView on purpose: a delta never replaces the thread's view, so the timeline (which selects the
   * view) does not re-project, and HostClient wakes listeners for these deltas at most every TOOL_OUTPUT_BATCH_MS
   * (PRD part3/toolcalls.md 6.6). Cleared when the item completes, the thread resets or is closed.
   */
  toolOutput: Record<string, Record<string, ToolOutput>>;
}

/** base: UTF-16 units of the stream before text that are not kept (a command's output keeps its last
 * COMMAND_OUTPUT_TAIL_UTF16 units, as the host does); omitted when text is the whole stream. rev: how many times the
 * host replaced this output (text_append replace, or an older host's offset-0 snapshot); a reader that holds a view of
 * the text builds it again when rev changes, since a replacement may change text it already showed. Omitted when 0. */
export interface ToolOutput {
  kind: ToolOutputKind;
  text: string;
  base?: number;
  rev?: number;
  /** Its item (or run) ended and the log holds no copy of this output: kept for the row as its only copy, under the run
   * it belongs to (owner P1 2026-12-01: keep live output until a persisted blob exists). */
  finishedRunId?: string;
}

/** Marks one item's live output (or every live output of the thread) finished under runId, keeping it as the row's copy
 * while the log has none; the oldest finished ones past FINISHED_OUTPUTS_KEPT go. */
export function finishToolOutput(state: HostState, threadId: string, runId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs) return state;
  const next = finishToolOutputMap(outputs, runId, itemId);
  if (next === outputs) return state;
  return { ...state, toolOutput: { ...state.toolOutput, [threadId]: next as Record<string, ToolOutput> } };
}

/** Preserves Web's mutable `{ base, text }` return signature over `@goat2/client`'s `appendStream`. */
export function appendStream(
  held: { base: number; text: string } | null,
  frame: { offset: number; text: string; replace?: boolean | undefined },
): { base: number; text: string } | "same" | "resync" {
  return sharedAppendStream(held, frame);
}

/** Preserves Web's mutable `{ base, text }` return signature over `@goat2/client`'s `keepTail`. */
export function keepTail(
  stream: { base: number; text: string },
  max: number,
): { base: number; text: string } {
  return sharedKeepTail(stream, max);
}

/** The units of a command's live output kept: the host's tail (contracts limits.ts, E2 48c281a2850; v1
 * TERMINAL_OUTPUT_TAIL_CHARS, packages/shared/src/terminalOutput.ts:42 @916b5ccc1b2). */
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
  /** Frames the client must send in response (resync_item). */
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

/** The run whose folded-turn page `reqId` is, or null for any other page. */
function foldPageRun(view: ThreadView, reqId: string): string | null {
  for (const runId in view.foldPages) if (view.foldPages[runId]?.reqId === reqId) return runId;
  return null;
}

/** The view without one folded turn's page and, when `loaded`, without its digest. */
function withoutFoldPage(view: ThreadView, runId: string, loaded: boolean): ThreadView {
  const { [runId]: _done, ...pages } = view.foldPages ?? {};
  const foldedTurns = loaded ? view.foldedTurns?.filter((digest) => digest.runId !== runId) : view.foldedTurns;
  const next: ThreadView = { ...view, foldPages: hasKeys(pages) ? pages : undefined, foldedTurns: foldedTurns && foldedTurns.length > 0 ? foldedTurns : undefined };
  if (next.foldPages === undefined) delete next.foldPages;
  if (next.foldedTurns === undefined) delete next.foldedTurns;
  return next;
}

/**
 * The folded turns thread find starts loading (Perf-R6a), newest first: every one without a page in flight, failed ones
 * included (find asks again only when it retries).
 */
export function foldedTurnsToLoad(view: Pick<ThreadView, "foldedTurns" | "foldPages">): string[] {
  return (view.foldedTurns ?? []).filter((turn) => view.foldPages?.[turn.runId]?.reqId == null).map((turn) => turn.runId).reverse();
}

/**
 * Starts (or retries) loading one folded turn's omitted lines (Perf-R6a): the read_page for its newest part and the view
 * that waits for it, or null when the turn is not folded, a page for it is already out, or a remote thread's machine is
 * not known yet. `reqId` is a fresh client id; later pages are named `reqId:before`. The answers merge by seq (page
 * frame) without touching scroll-back.
 */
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

/** A folded turn's page arrived: its lines merge in (scroll-back and live trimming leave them be), and either the next
 * page goes out or the turn is loaded and its digest is dropped. */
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

/** A view's lines cut to the live window, with what the cut changes beside them. */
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

/**
 * Nobody reads the older lines loaded into this thread any more: its live window applies again, now and for what streams
 * next. A thread that is still reading a page keeps them.
 */
export function releaseOlderLines(state: HostState, threadId: string): HostState {
  const view = state.threads[threadId];
  if (!view?.loadedOlder || view.pageReqId !== null || view.backfillReqId != null) return state;
  if (Object.values(view.foldPages ?? {}).some((page) => page.reqId != null)) return state;
  return withThread(state, threadId, (v) => ({ ...v, ...windowedLines(v, v.lines), loadedOlder: false }));
}

/** The newest run.started's runId in these lines, or the given runId when none started (its own start never arrived). */
function newestRunStartedOf(lines: ReadonlyArray<LogLine>, fallback: string): string {
  return newestRunId(lines) ?? fallback;
}

/** Whether a completion of run runId belongs to the thread's newest run (or no run start is held): only then does it end
 * the live stream and tool output, which are always the newest run's. A late completion of an older run whose engine
 * reused the item id leaves them (owner P1 2026-11-30). */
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

/** Clears transient live state (running items, partial streaming text, tool output) for an ended thread run, when the
 * ended card has applied the thread's newest run (else the live state is a newer run's and stays). */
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
  // The ended run's outputs stay as their rows' copies until the log holds them (owner P1 2026-12-01).
  return finishToolOutput(next, threadId, (view && newestRunId(view.lines)) ?? "");
}

/** The state without one thread's tool output (or one item of it); the same object when there is none. */
export function dropToolOutput(state: HostState, threadId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs || (itemId !== undefined && outputs[itemId] === undefined)) return state;
  const { [threadId]: _thread, ...rest } = state.toolOutput;
  if (itemId === undefined) return { ...state, toolOutput: rest };
  const { [itemId]: _item, ...items } = outputs;
  return { ...state, toolOutput: hasKeys(items) ? { ...rest, [threadId]: items } : rest };
}

/** True when the frame only changes HostState.toolOutput (HostClient batches its wake-up). */
export function isToolOutputFrame(state: HostState, frame: HostFrame): boolean {
  return frame.type === "text_append" &&
    (isToolOutputKind(frame.streamKind) || state.toolOutput[frame.threadId]?.[frame.itemId] !== undefined);
}

/** Apply one host frame. Frames for a subscription that is not current are ignored. */
export function apply(state: HostState, frame: HostFrame): ApplyResult {
  const none = (s: HostState): ApplyResult => ({ state: s, outgoing: [] });
  if (frame.type !== "card_removed" && "threadId" in frame && "machine" in frame && frame.machine && typeof frame.threadId === "string" && !threadKeyParts(frame.threadId)) {
    frame = { ...frame, threadId: threadKey(frame.threadId, frame.machine) } as HostFrame;
  }
  switch (frame.type) {
    case "cards_reset": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const cardsResets = (state.cardsResets ?? 0) + 1;
      // A machine-scoped reset (R-D remote cards, subscribe_cards includeRemote): only that machine's cards and its
      // cursor entry start over; local cards, bots and the caught-up state stay (contracts subscribe.rs CardsReset).
      if (frame.machine) {
        const nodeId = frame.machine.nodeId;
        // Zero-allocation check first: keep the same cards object when the machine had none (100-machine fan-out).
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
      return none({ ...state, cards: {}, bots: {}, botWork: {}, cardsCaughtUp: false, cardCursor: null, cardsResets, machinesReplaying: [] });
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
      // The run ended: the host may have cleared its running/streaming state without a line (interrupt, session drop).
      // needs_you keeps them: an approval or question opens while the run (and the tool awaiting it) is still live,
      // and the host does not resend the start after the answer (review P1 on a273536).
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
      // A steady feed catches up after every push. The list is compared by identity (a change of it sends every card watcher
      // back to look at everything), so an empty one stays the same empty one.
      return none({ ...state, cardsCaughtUp: true, cardCursor: frame.cursor, machinesReplaying: state.machinesReplaying?.length === 0 ? state.machinesReplaying : [] });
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
      return none(dropToolOutput(withThread(state, frame.threadId, (t) => {
        const botResultSeed = t.botResultSeed !== undefined || t.lines.some((line) => line.type === "user.notified") ? botResultWatermarkSeed(t.botResultSeed, t.lines) : undefined;
        return { ...emptyThread(t.threadId, t.subId), resetCount: t.resetCount + 1, ...(botResultSeed !== undefined ? { botResultSeed } : {}), ...(frame.reason === "thread_missing" ? { subscriptionError: "Thread not found." } : {}) };
      }), frame.threadId));
    case "thread_event": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const line = frame.line;
      // A run.finished for a run older than the newest run.started held is late: the newer run is live.
      const lateFinish = line.type === "run.finished" && newestRunStartedOf(t.lines, line.runId) !== line.runId;
      const updated = withThread(state, frame.threadId, (v) => {
        // In order (the live stream and a replay): append; only an out-of-order line pays for the merge and sort.
        const last = v.lines[v.lines.length - 1];
        const appended = !last || line.seq > last.seq ? [...v.lines, line] : mergeLines(v.lines, [line]);
        const reading = v.loadedOlder || v.pageReqId !== null || v.backfillReqId != null;
        const next: ThreadView = { ...v, ...(reading ? { lines: appended } : windowedLines(v, appended)) };
        if (next.endingWork) next.endingWork = endingWorkWithLine(next.endingWork, line) ?? null;
        if (line.type === "checkpoint") {
          // Replay after a reset starts here; earlier lines are only reachable by read_page.
          if (v.lines.length === 0) { next.hasOlder = line.seq > 1; next.childHasOlder = line.seq > 1; }
          next.checkpointFold = line.fold;
          next.nativeAgents = line.fold.nativeAgents;
          next.nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
          next.nativeAgentsFrom = line.fold.nativeAgentsFrom;
          if (line.fold.lastSettledTurnId !== undefined) next.lastSettledTurnId = line.fold.lastSettledTurnId;
        }
        // Items are (runId, itemId): an engine may reuse an id in a later run (owner P1 2026-11-30, ACP ids), so a
        // completion ends only its own run's live row and stream.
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
          // Only that run's running rows; a late run.finished (a newer run has started since) leaves the newer run's
          // rows, text and tool output alone (lane E's G12 review P2 on 8a5139c).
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
      // A finished item's live output goes once its line holds the output (inline or a blob); otherwise it stays as the
      // row's only copy (owner P1 2026-12-01: the host kept no copy of omitted tool output).
      if (line.type === "item.completed") {
        if (!completesNewestRun(updated.threads[frame.threadId]?.lines ?? [], line.runId)) return none(updated);
        return none(outputPersisted(line) ? dropToolOutput(updated, frame.threadId, line.item.id) : finishToolOutput(updated, frame.threadId, line.runId, line.item.id));
      }
      if (line.type === "run.finished" && !lateFinish) return none(finishToolOutput(updated, frame.threadId, line.runId));
      return none(updated);
    }
    case "thread_event_batch": {
      // Single-pass CoW fold for replay batches (acceptBatches): identical semantics to sequential thread_event frames,
      // with one lines array allocation and one ThreadView/threads/HostState copy per batch instead of N copies.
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
          ...v, caughtUp: true, subscriptionError: null, subscriptionErrorCode: null, cursor: frame.cursor,
          childHasOlder: v.childHasOlder || hasGap || inherited?.status === "pending",
          hasOlder: v.hasOlder || hasGap || inherited?.status === "pending" || inherited?.nextCursor !== undefined,
          ...(replayGap !== null ? { replayGap } : { replayGap: null }),
          ...(inherited ? { inherited: mergeInherited(v.inherited, inherited), inheritedStatus: inheritedStatus(inherited) } : {}),
          nativeAgents: frame.nativeAgents ?? v.checkpointFold?.nativeAgents,
          nativeAgentsTruncated: frame.nativeAgentsTruncated ?? v.checkpointFold?.nativeAgentsTruncated,
          nativeAgentsFrom: frame.nativeAgentsFrom ?? v.checkpointFold?.nativeAgentsFrom,
          ...(frame.lastSettledTurnId !== undefined ? { lastSettledTurnId: frame.lastSettledTurnId } : {}),
          replayRule: frame.replayRule ?? 0,
          // What runs now follows this frame. Work that ended while the client was away does not.
          liveWork: null,
          endingWork: null,
          // Only a fresh or reset replay folds; a cursor resume sends no digests and the held ones still stand.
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
      // Its item.completed already arrived (a start replayed late): the finished item wins.
      // Its own run's completion only: a later run may reuse the id (owner P1 2026-11-30).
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
      // The item's first delta fixes its kind; reuse streamKinds reference on every subsequent delta.
      const nextStreamKinds = update.streamKindChanged ? { ...t.streamKinds, [update.itemId]: update.streamKind } : t.streamKinds;
      return none(withThread(state, frame.threadId, (v) => {
        const streamed = { ...v, streaming: { ...v.streaming, [update.itemId]: update.text }, streamKinds: nextStreamKinds };
        // A stream's first text is when its row shows (the timeline draws a live stream in the newest run).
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
      // Terminal and provider subscriptions are handled directly by HostClient.
      return none(state);
    case "inbox":
    case "attention":
    case "settings":
    case "projects":
    case "host_status":
    case "fleet":
      // These feeds belong to their own views; the thread store ignores them.
      return none(state);
    case "ping":
      return { state, outgoing: [{ type: "pong", at: frame.at }] };
    case "error":
      // C5-28: payload_too_large skips one oversized line and keeps the subscription open; it is not a view failure.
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
    case "command_result":
      return none(state);
    default:
      // Future host frames and feeds not yet consumed by this UI are ignored.
      return none(state);
  }
}
