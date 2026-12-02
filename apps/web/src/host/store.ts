// Pure folds over host frames (docs/structure/30_wire.md, crates/goat2-contracts subscribe.rs + log.rs).
// No I/O here: HostClient feeds frames in and sends whatever `apply` asks for (resync_item).
import type {
  BotProfile, CardCursor, ClientFrame, Fold, HostFrame, LogLine, ThreadCard,
  ThreadCursor, TurnItem, ContentStreamKind, ThreadTokenUsageSnapshot, NativeAgentSummary,
} from "./wire.ts";
import { trimLiveLines } from "./liveLineWindow.ts";
import { COMMAND_OUTPUT_TAIL_UTF16, isKnownTurnItem } from "@goat2/contracts-rs";
import { presentFenced } from "./deriveThread.ts";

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

export {
  botRows,
  preparationFailed,
  workerThreads,
  type BotRowData,
  type BotState,
} from "./cardSelectors.ts";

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
  /** True once older history pages were explicitly loaded into this view (pauses live checkpoint trimming so scroll-back is never undone). */
  loadedOlder?: boolean;
  /** reqId of the read_page in flight, if any; other page answers are stale. */
  pageReqId: string | null;
  pageError?: string | null;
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
   * How many thread_reset frames this view has taken (P3-A request). A reset and its replay can reach listeners in one
   * coalesced notification with the same epoch and cursor, so a controller that must drop state derived from the
   * pre-reset history watches this instead. Kept across the reset itself; 0 for a new view.
   */
  resetCount: number;
  /** Latest live token usage (thread_usage frame, not stored by the host); the card's contextUsage is the fallback. */
  usage: { usage: ThreadTokenUsageSnapshot; updatedAt: string } | null;
  /** Fold restored from the latest checkpoint line, if the replay started there. */
  checkpointFold: Fold | null;
  nativeAgents?: NativeAgentSummary[] | undefined;
  nativeAgentsTruncated?: number | undefined;
  nativeAgentsFrom?: number | undefined;
  /** The host's replay rule from the last thread_caught_up (absent = 0, or lines restored from a cache saved before it
   * was kept). HostClient drops lines kept under another rule (G28). */
  replayRule?: number | undefined;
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

/** Finished outputs kept per thread (the newest; each is at most a command tail). */
const FINISHED_OUTPUTS_KEPT = 64;

function hasKeys(record: Record<string, unknown>): boolean {
  for (const _ in record) return true;
  return false;
}

/** Marks one item's live output (or every live output of the thread) finished under runId, keeping it as the row's copy
 * while the log has none; the oldest finished ones past FINISHED_OUTPUTS_KEPT go. */
export function finishToolOutput(state: HostState, threadId: string, runId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs) return state;
  if (itemId !== undefined) {
    const cur = outputs[itemId];
    if (!cur || cur.finishedRunId !== undefined) return state;
    const items: Record<string, ToolOutput> = { ...outputs, [itemId]: { ...cur, finishedRunId: runId } };
    pruneFinishedToolOutputs(items);
    return { ...state, toolOutput: { ...state.toolOutput, [threadId]: items } };
  }
  let anyUnfinished = false;
  for (const id in outputs) {
    const cur = outputs[id];
    if (cur && cur.finishedRunId === undefined) {
      anyUnfinished = true;
      break;
    }
  }
  if (!anyUnfinished) return state;
  const items: Record<string, ToolOutput> = { ...outputs };
  for (const id in items) {
    const cur = items[id];
    if (cur && cur.finishedRunId === undefined) items[id] = { ...cur, finishedRunId: runId };
  }
  pruneFinishedToolOutputs(items);
  return { ...state, toolOutput: { ...state.toolOutput, [threadId]: items } };
}

function pruneFinishedToolOutputs(items: Record<string, ToolOutput>): void {
  const finished: string[] = [];
  for (const id in items) {
    if (items[id]?.finishedRunId !== undefined) finished.push(id);
  }
  const excess = finished.length - FINISHED_OUTPUTS_KEPT;
  for (let i = 0; i < excess; i++) {
    const id = finished[i];
    if (id !== undefined) delete items[id];
  }
}

/** Whether a finished item's line holds its output: inline, or in a blob (data rule 2026-12-01, ItemCompleted.blob). */
function outputPersisted(line: { readonly item: TurnItem; readonly blob?: unknown }): boolean {
  return typeof (line.item as { output?: unknown }).output === "string" || (line.blob !== undefined && line.blob !== null);
}

function newestRunId(lines: ThreadView["lines"]): string | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l && l.type === "run.started") return l.runId;
  }
  return null;
}

/** The units of a command's live output kept: the host's tail (contracts limits.ts, E2 48c281a2850; v1
 * TERMINAL_OUTPUT_TAIL_CHARS, packages/shared/src/terminalOutput.ts:42 @916b5ccc1b2). */
export { COMMAND_OUTPUT_TAIL_UTF16 };

/**
 * One text_append into a stream held as {base, text} (text is the stream from unit base on). replace: the host's copy
 * from offset on (a snapshot, a resync, or the tail of a command the subscriber fell behind on); offset 0 without it is
 * an older host's snapshot. Otherwise an append at the end extends it, one that overlaps what is held (with the same
 * text there) adds only what is new, and a gap past the end or a different overlap means: resync. "same" when nothing
 * new arrived.
 */
export function appendStream(held: { base: number; text: string } | null, frame: { offset: number; text: string; replace?: boolean | undefined }): { base: number; text: string } | "same" | "resync" {
  if (frame.replace === true) return { base: frame.offset, text: frame.text };
  if (frame.offset === 0) {
    // Guard duplicate/replayed offset-0 chunks (without replace: true): never truncate an already-received longer stream.
    if (held !== null) {
      if (held.base === 0) {
        if (frame.text.length <= held.text.length && held.text.startsWith(frame.text)) return "same";
      } else {
        if (frame.text.length <= held.base) return "same";
        if (frame.text.length <= held.base + held.text.length && held.text.startsWith(frame.text.slice(held.base))) return "same";
      }
    }
    return { base: 0, text: frame.text };
  }
  const base = held?.base ?? 0;
  const text = held?.text ?? "";
  const end = base + text.length;
  if (frame.offset > end) return "resync";
  // Wholly before the kept start: text already seen and let go.
  if (frame.offset + frame.text.length <= base) return "same";
  // The part this append shares with what is held must be the same text (the host only ever appends); anything else
  // means the copies diverged: resync. Only the held part is compared (the host may resend from before our base).
  const from = Math.max(frame.offset, base);
  const shared = Math.min(end, frame.offset + frame.text.length);
  if (frame.text.slice(from - frame.offset, shared - frame.offset) !== text.slice(from - base, shared - base)) return "resync";
  if (frame.offset + frame.text.length <= end) return "same";
  return { base, text: text + frame.text.slice(end - frame.offset) };
}

/** A stream cut to its last max units, never between the two halves of a surrogate pair. */
export function keepTail(stream: { base: number; text: string }, max: number): { base: number; text: string } {
  if (stream.text.length <= max) return stream;
  let cut = stream.text.length - max;
  const unit = stream.text.charCodeAt(cut);
  if (unit >= 0xdc00 && unit <= 0xdfff) cut += 1;
  return { base: stream.base + cut, text: stream.text.slice(cut) };
}
export type ToolOutputKind = Extract<ContentStreamKind, "command_output" | "file_change_output">;

/** Stream kinds that carry tool output (v1 RuntimeContentStreamKind, providerRuntime.ts:88-89). */
export function isToolOutputKind(kind: ContentStreamKind | null | undefined): kind is ToolOutputKind {
  return kind === "command_output" || kind === "file_change_output";
}

export const emptyState = (): HostState => ({
  cardsSubId: null, cardsCaughtUp: false, cardCursor: null, cards: {}, bots: {}, threads: {}, toolOutput: {},
});

export const emptyThread = (threadId: string, subId: string | null): ThreadView => ({
  threadId, subId, caughtUp: false, cursor: null, lines: [], hasOlder: false, pageReqId: null,
  streaming: {}, streamKinds: {}, running: {}, resetCount: 0, usage: null, checkpointFold: null,
});

/** Merge lines by seq (dedupe, ascending). */
export function mergeLines(a: LogLine[], b: LogLine[]): LogLine[] {
  const bySeq = new Map<number, LogLine>();
  for (const l of a) bySeq.set(l.seq, l);
  for (const l of b) bySeq.set(l.seq, l);
  return [...bySeq.values()].sort((x, y) => x.seq - y.seq);
}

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

/** True when a card status means no run is currently live (needs_you keeps live run items). */
export function isEndedCardStatus(status: ThreadCard["status"]): boolean {
  return status === "idle" || status === "queued" || status === "failed";
}

/** The newest run.started's runId in these lines, or the given runId when none started (its own start never arrived). */
function newestRunStartedOf(lines: ReadonlyArray<LogLine>, fallback: string): string {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l && l.type === "run.started") return l.runId;
  }
  return fallback;
}

/** Whether a completion of run runId belongs to the thread's newest run (or no run start is held): only then does it end
 * the live stream and tool output, which are always the newest run's. A late completion of an older run whose engine
 * reused the item id leaves them (owner P1 2026-11-30). */
function completesNewestRun(lines: ThreadView["lines"], runId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l && l.type === "run.started") return l.runId === runId;
  }
  return true;
}

/** Whether the newest run already completed itemId (a live frame is always the newest run's; an earlier run's completion
 * of the same id is another item, owner P1 2026-11-30). With no run start held, any completion counts. */
function completedInNewestRun(lines: ThreadView["lines"], itemId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (!l) continue;
    if (l.type === "item.completed" && l.item.id === itemId) return true;
    if (l.type === "run.started") return false;
  }
  return false;
}

/** Whether itemId already has a matching item.completed line (reverse scan; stops early at its own run.started). */
function hasCompletedItem(lines: ThreadView["lines"], itemId: string, runId: string | null): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (!l) continue;
    if (l.type === "item.completed" && l.item.id === itemId && (runId === null || l.runId === runId)) return true;
    if (runId !== null && l.type === "run.started" && l.runId === runId) return false;
  }
  return false;
}

function cardPassedNewestRun(view: ThreadView, card: Pick<ThreadCard, "appliedSeq">): boolean {
  for (let i = view.lines.length - 1; i >= 0; i--) {
    const l = view.lines[i];
    if (l && l.type === "run.started") return card.appliedSeq >= l.seq;
  }
  return card.appliedSeq >= (view.lines.at(-1)?.seq ?? 0);
}

// A native child can start another turn after its parent run ends, using the same item id.
function reopenedNative(item: TurnItem, lines: ThreadView["lines"]): boolean {
  if (!isKnownTurnItem(item) || item.type !== "subagent" || item.origin !== "provider_native" || item.status !== "running") return false;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (!line || line.type !== "item.completed" || line.item.id !== item.id) continue;
    if (
      !isKnownTurnItem(line.item) ||
      line.item.type !== "subagent" ||
      line.item.origin !== "provider_native" ||
      line.item.runId !== item.runId ||
      line.item.driver !== item.driver ||
      line.item.subagentId !== item.subagentId
    ) return false;
    return Date.parse(item.updatedAt) > Date.parse(line.item.updatedAt);
  }
  return false;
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

/** Every card the host has is here: caught up, and no machine's cards are being sent again after its reset. A card that
 * is missing now is really gone (or not made yet), not on its way back. */
export function cardsSettled(state: Pick<HostState, "cardsCaughtUp" | "machinesReplaying">): boolean {
  return state.cardsCaughtUp && (state.machinesReplaying?.length ?? 0) === 0;
}

/** Apply one host frame. Frames for a subscription that is not current are ignored. */
export function apply(state: HostState, frame: HostFrame): ApplyResult {
  const none = (s: HostState): ApplyResult => ({ state: s, outgoing: [] });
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
        let cardCursor = state.cardCursor;
        if (state.cardCursor !== null && state.cardCursor.remotes?.some((r) => r.nodeId === nodeId)) {
          const remotes = state.cardCursor.remotes.filter((r) => r.nodeId !== nodeId);
          cardCursor = { epoch: state.cardCursor.epoch, cardSeq: state.cardCursor.cardSeq, ...(remotes.length > 0 ? { remotes } : {}) };
        }
        const machinesReplaying = [...(state.machinesReplaying ?? []).filter((id) => id !== nodeId), nodeId];
        return none({ ...state, cards, cardCursor, cardsResets, machinesReplaying });
      }
      return none({ ...state, cards: {}, bots: {}, cardsCaughtUp: false, cardCursor: null, cardsResets, machinesReplaying: [] });
    }
    case "card_changed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const prev = state.cards[frame.card.id];
      if (prev && prev.cardSeq > frame.card.cardSeq) return none(state);
      const nextCard = presentFenced(frame.card);
      if (prev === nextCard) {
        return none(isEndedCardStatus(nextCard.status) ? clearEndedThreadTransient(state, nextCard.id, nextCard) : state);
      }
      const cards = { ...state.cards, [nextCard.id]: nextCard };
      // The run ended: the host may have cleared its running/streaming state without a line (interrupt, session drop).
      // needs_you keeps them: an approval or question opens while the run (and the tool awaiting it) is still live,
      // and the host does not resend the start after the answer (review P1 on a273536).
      if (isEndedCardStatus(nextCard.status)) {
        return none(clearEndedThreadTransient({ ...state, cards }, nextCard.id, nextCard));
      }
      return none({ ...state, cards });
    }
    case "card_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      if (state.cards[frame.threadId] === undefined) return none(state);
      const { [frame.threadId]: _gone, ...rest } = state.cards;
      return none({ ...state, cards: rest });
    }
    case "cards_caught_up":
      if (frame.subId !== state.cardsSubId) return none(state);
      return none({ ...state, cardsCaughtUp: true, cardCursor: frame.cursor, machinesReplaying: [] });
    case "bot_changed":
      if (frame.subId !== state.cardsSubId) return none(state);
      if (state.bots[frame.bot.botId] === frame.bot) return none(state);
      return none({ ...state, bots: { ...state.bots, [frame.bot.botId]: frame.bot } });
    case "bot_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      if (state.bots[frame.botId] === undefined) return none(state);
      const { [frame.botId]: _gone, ...rest } = state.bots;
      return none({ ...state, bots: rest });
    }
    case "thread_reset":
      if (state.threads[frame.threadId]?.subId !== frame.subId) return none(state);
      return none(dropToolOutput(withThread(state, frame.threadId, (t) => ({ ...emptyThread(t.threadId, t.subId), resetCount: t.resetCount + 1 })), frame.threadId));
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
        const windowed = v.loadedOlder || v.pageReqId !== null ? { lines: appended, trimmed: false } : trimLiveLines(appended);
        const next: ThreadView = { ...v, lines: windowed.lines, ...(windowed.trimmed ? { hasOlder: true } : {}) };
        if (line.type === "checkpoint") {
          // Replay after a reset starts here; earlier lines are only reachable by read_page.
          if (v.lines.length === 0) next.hasOlder = line.seq > 1;
          next.checkpointFold = line.fold;
          next.nativeAgents = line.fold.nativeAgents;
          next.nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
          next.nativeAgentsFrom = line.fold.nativeAgentsFrom;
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
    case "thread_caught_up": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, caughtUp: true, cursor: frame.cursor,
        nativeAgents: frame.nativeAgents ?? v.checkpointFold?.nativeAgents,
        nativeAgentsTruncated: frame.nativeAgentsTruncated ?? v.checkpointFold?.nativeAgentsTruncated,
        nativeAgentsFrom: frame.nativeAgentsFrom ?? v.checkpointFold?.nativeAgentsFrom,
        replayRule: frame.replayRule ?? 0,
      })));
    }
    case "page": {
      const t = state.threads[frame.threadId];
      if (!t || t.pageReqId !== frame.reqId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({
        ...v, lines: mergeLines(frame.lines, v.lines), hasOlder: frame.hasMore, loadedOlder: true, pageReqId: null, pageError: null,
      })));
    }
    case "item_started": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      if (t.running[frame.item.id] === frame.item) return none(state);
      // Its item.completed already arrived (a start replayed late): the finished item wins.
      // Its own run's completion only: a later run may reuse the id (owner P1 2026-11-30).
      if (hasCompletedItem(t.lines, frame.item.id, frame.item.runId) && !reopenedNative(frame.item, t.lines)) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, running: { ...v.running, [frame.item.id]: frame.item } })));
    }
    case "text_append": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      let output = state.toolOutput[frame.threadId]?.[frame.itemId];
      if (output?.finishedRunId !== undefined) {
        // A finished output is never written again; a stream for its id is a later run's (an engine reused the id).
        if (newestRunId(t.lines) === output.finishedRunId || completedInNewestRun(t.lines, frame.itemId)) return none(state);
        output = undefined;
      }
      if (output !== undefined || isToolOutputKind(frame.streamKind)) {
        // An item the log finished never gets a live entry again: no snapshot, replace (any offset) or append (lane E's G12
        // review P1 on 8a5139c: a bounded command-tail replace after item.completed won over the logged output).
        if (output === undefined && completedInNewestRun(t.lines, frame.itemId)) {
          return none(state);
        }
        // Tool output: kept beside the thread view (see HostState.toolOutput) as the host keeps it, a bounded tail for
        // command output (base: what is not kept, shown as v1's "Earlier output not shown").
        const next = appendStream(output ? { base: output.base ?? 0, text: output.text } : null, frame);
        if (next === "resync") return { state, outgoing: [{ type: "resync_item", subId: frame.subId, itemId: frame.itemId }] };
        if (next === "same") return none(state);
        const kind = output?.kind ?? (frame.streamKind as ToolOutputKind);
        const kept = kind === "command_output" ? keepTail(next, COMMAND_OUTPUT_TAIL_UTF16) : next;
        const replaced = output !== undefined && (frame.replace === true || frame.offset === 0);
        const rev = (output?.rev ?? 0) + (replaced ? 1 : 0);
        const value: ToolOutput = { kind, text: kept.text, ...(kept.base > 0 ? { base: kept.base } : {}), ...(rev > 0 ? { rev } : {}) };
        return none({ ...state, toolOutput: { ...state.toolOutput, [frame.threadId]: { ...state.toolOutput[frame.threadId], [frame.itemId]: value } } });
      }
      const have = t.streaming[frame.itemId];
      if (have === undefined && completedInNewestRun(t.lines, frame.itemId)) {
        return none(state);
      }
      // Streamed text is held whole (only command output is ever cut by the host, base > 0): a replace sets it.
      const next = appendStream(have === undefined ? null : { base: 0, text: have }, { text: frame.text, replace: frame.replace, offset: frame.replace === true ? 0 : frame.offset });
      if (next === "resync") return { state, outgoing: [{ type: "resync_item", subId: frame.subId, itemId: frame.itemId }] };
      if (next === "same") return none(state);
      // The item's first delta fixes its kind; reuse streamKinds reference on every subsequent delta.
      const existingKind = t.streamKinds[frame.itemId];
      const desiredKind = existingKind ?? frame.streamKind ?? "assistant_text";
      const nextStreamKinds = existingKind === desiredKind ? t.streamKinds : { ...t.streamKinds, [frame.itemId]: desiredKind };
      return none(withThread(state, frame.threadId, (v) => ({
        ...v,
        streaming: { ...v.streaming, [frame.itemId]: next.text },
        streamKinds: nextStreamKinds,
      })));
    }
    case "thread_usage": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, usage: { usage: frame.usage, updatedAt: frame.updatedAt } })));
    }
    case "terminal_output":
    case "terminal_exited":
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
      if (frame.reqId) {
        for (const id in state.threads) {
          const thread = state.threads[id];
          if (thread && thread.pageReqId === frame.reqId) {
            return none(withThread(state, thread.threadId, (v) => ({ ...v, pageReqId: null, pageError: frame.message || frame.code })));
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

type ThreadEventFrame = Extract<HostFrame, { type: "thread_event" }>;
type TextAppendFrame = Extract<HostFrame, { type: "text_append" }>;

/**
 * Folds a contiguous burst of `thread_event` frames for one `(threadId, subId)` in O(N)
 * instead of O(N^2) per-frame array copying, trimming at checkpoint boundaries once at the end.
 */
function applyThreadEventRun(state: HostState, frames: ReadonlyArray<ThreadEventFrame>): HostState {
  const first = frames[0];
  if (!first) return state;
  const threadId = first.threadId;
  const initialView = state.threads[threadId];
  if (!initialView || initialView.subId !== first.subId) return state;

  let lines = initialView.lines.slice();
  let hasOlder = initialView.hasOlder;
  let checkpointFold = initialView.checkpointFold;
  let nativeAgents = initialView.nativeAgents;
  let nativeAgentsTruncated = initialView.nativeAgentsTruncated;
  let nativeAgentsFrom = initialView.nativeAgentsFrom;
  let running = initialView.running;
  let runningCopied = false;
  let streaming = initialView.streaming;
  let streamingCopied = false;
  let streamKinds = initialView.streamKinds;
  let streamKindsCopied = false;
  let toolState = state;

  for (let i = 0; i < frames.length; i++) {
    const frame = frames[i];
    if (!frame) continue;
    const line = frame.line;
    const wasEmpty = lines.length === 0;
    const lateFinish = line.type === "run.finished" && newestRunStartedOf(lines, line.runId) !== line.runId;
    const last = lines[lines.length - 1];
    if (!last || line.seq > last.seq) {
      lines.push(line);
    } else {
      lines = mergeLines(lines, [line]);
    }

    if (line.type === "checkpoint") {
      if (wasEmpty) hasOlder = line.seq > 1;
      checkpointFold = line.fold;
      nativeAgents = line.fold.nativeAgents;
      nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
      nativeAgentsFrom = line.fold.nativeAgentsFrom;
    }

    if (line.type === "item.completed") {
      const runningItem = running[line.item.id];
      if (runningItem !== undefined && (runningItem.runId ?? line.runId) === line.runId) {
        if (!runningCopied) {
          running = { ...running };
          runningCopied = true;
        }
        delete running[line.item.id];
      }
      const finishesNewest = completesNewestRun(lines, line.runId);
      if (streaming[line.item.id] !== undefined && finishesNewest) {
        if (!streamingCopied) {
          streaming = { ...streaming };
          streamingCopied = true;
        }
        delete streaming[line.item.id];
        if (streamKinds[line.item.id] !== undefined) {
          if (!streamKindsCopied) {
            streamKinds = { ...streamKinds };
            streamKindsCopied = true;
          }
          delete streamKinds[line.item.id];
        }
      }
      if (finishesNewest) {
        toolState = outputPersisted(line)
          ? dropToolOutput(toolState, threadId, line.item.id)
          : finishToolOutput(toolState, threadId, line.runId, line.item.id);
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
          runningCopied = true;
        }
      }
      if (!lateFinish) {
        if (hasKeys(streaming)) {
          streaming = {};
          streamingCopied = true;
        }
        if (hasKeys(streamKinds)) {
          streamKinds = {};
          streamKindsCopied = true;
        }
        toolState = finishToolOutput(toolState, threadId, line.runId);
      }
    }
  }

  const windowed =
    initialView.loadedOlder || initialView.pageReqId !== null
      ? { lines, trimmed: false }
      : trimLiveLines(lines);

  const nextView: ThreadView = {
    ...initialView,
    lines: windowed.lines,
    hasOlder: windowed.trimmed ? true : hasOlder,
    checkpointFold,
    nativeAgents,
    nativeAgentsTruncated,
    nativeAgentsFrom,
    running,
    streaming,
    streamKinds,
  };
  return {
    ...toolState,
    threads: { ...toolState.threads, [threadId]: nextView },
  };
}

/** Folds a contiguous burst of non-tool-output `text_append` deltas for one `(threadId, subId)` into one commit. */
function applyTextAppendRun(state: HostState, frames: ReadonlyArray<TextAppendFrame>): ApplyResult {
  const first = frames[0];
  if (!first) return { state, outgoing: [] };
  const threadId = first.threadId;
  const view = state.threads[threadId];
  if (!view || view.subId !== first.subId) return { state, outgoing: [] };

  let streaming = view.streaming;
  let streamingChanged = false;
  let streamKinds = view.streamKinds;
  let streamKindsChanged = false;
  const outgoing: ClientFrame[] = [];

  for (let i = 0; i < frames.length; i++) {
    const frame = frames[i];
    if (!frame) continue;
    const have = streaming[frame.itemId];
    if (have === undefined && completedInNewestRun(view.lines, frame.itemId)) {
      continue;
    }
    const next = appendStream(have === undefined ? null : { base: 0, text: have }, {
      text: frame.text,
      replace: frame.replace,
      offset: frame.replace === true ? 0 : frame.offset,
    });
    if (next === "resync") {
      outgoing.push({ type: "resync_item", subId: frame.subId, itemId: frame.itemId });
      continue;
    }
    if (next === "same") continue;
    if (!streamingChanged) {
      streaming = { ...streaming };
      streamingChanged = true;
    }
    streaming[frame.itemId] = next.text;
    const existingKind = streamKinds[frame.itemId];
    const desiredKind = existingKind ?? frame.streamKind ?? "assistant_text";
    if (existingKind !== desiredKind) {
      if (!streamKindsChanged) {
        streamKinds = { ...streamKinds };
        streamKindsChanged = true;
      }
      streamKinds[frame.itemId] = desiredKind;
    }
  }

  if (!streamingChanged && !streamKindsChanged) {
    return { state, outgoing };
  }
  return {
    state: {
      ...state,
      threads: {
        ...state.threads,
        [threadId]: {
          ...view,
          streaming,
          streamKinds,
        },
      },
    },
    outgoing,
  };
}

/**
 * Apply a batch of host frames in arrival order with a single O(N) fold per contiguous thread burst.
 * Produces identical final `HostState` and `outgoing` frames as sequential `apply()` calls.
 */
export function applyBatch(state: HostState, frames: ReadonlyArray<HostFrame>): ApplyResult {
  if (frames.length === 0) return { state, outgoing: [] };
  if (frames.length === 1) {
    const only = frames[0];
    return only ? apply(state, only) : { state, outgoing: [] };
  }

  let current = state;
  const outgoing: ClientFrame[] = [];
  let i = 0;

  while (i < frames.length) {
    const frame = frames[i];
    if (!frame) {
      i += 1;
      continue;
    }

    if (frame.type === "thread_event") {
      let j = i + 1;
      while (j < frames.length) {
        const next = frames[j];
        if (!next || next.type !== "thread_event" || next.threadId !== frame.threadId || next.subId !== frame.subId) {
          break;
        }
        j += 1;
      }
      if (j - i > 1) {
        current = applyThreadEventRun(current, frames.slice(i, j) as ThreadEventFrame[]);
        i = j;
        continue;
      }
    }

    if (frame.type === "text_append" && !isToolOutputFrame(current, frame)) {
      let j = i + 1;
      while (j < frames.length) {
        const next = frames[j];
        if (
          !next ||
          next.type !== "text_append" ||
          next.threadId !== frame.threadId ||
          next.subId !== frame.subId ||
          isToolOutputFrame(current, next)
        ) {
          break;
        }
        j += 1;
      }
      if (j - i > 1) {
        const res = applyTextAppendRun(current, frames.slice(i, j) as TextAppendFrame[]);
        current = res.state;
        if (res.outgoing.length > 0) outgoing.push(...res.outgoing);
        i = j;
        continue;
      }
    }

    const res = apply(current, frame);
    current = res.state;
    if (res.outgoing.length > 0) outgoing.push(...res.outgoing);
    i += 1;
  }

  return { state: current, outgoing };
}
