// Pure folds over host frames (structure/30_wire.md, crates/goat2-contracts subscribe.rs + log.rs).
// No I/O here: HostClient feeds frames in and sends whatever `apply` asks for (resync_item).
import type {
  BotProfile, CardCursor, ClientFrame, Fold, HostFrame, LogLine, QueuedInput, RequestOpened, ThreadCard,
  ThreadCursor, TurnItem, ContentStreamKind, ThreadTokenUsageSnapshot, NativeAgentSummary,
} from "./wire.ts";
import { askAnswer } from "./askAnswer.ts";
import { COMMAND_OUTPUT_TAIL_UTF16, isKnownTurnItem } from "@goat2/contracts-rs";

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
  /** reqId of the read_page in flight, if any; other page answers are stale. */
  pageReqId: string | null;
  /** Live text for unfinished items, by itemId (UTF-16 lengths match the host offsets). */
  streaming: Record<string, string>;
  /** What each unfinished item streams (text_append streamKind; the first delta fixes it, absent = assistant_text). */
  streamKinds: Record<string, ContentStreamKind>;
  /** The run each unfinished item began streaming in (null: no run open then). Gap G12: a run's run.finished ends its
   * streams, so a cut-off answer never stays live after Stop (the host files the cut-off text as an interrupted item
   * just before run.finished, lane E; v1 ends an interrupted turn inside that turn). */
  streamRuns?: Record<string, string | null>;
  /** Items whose run ended while (or before) they streamed: later text for them is dropped, never resynced (G12 review:
   * a reconnect's snapshot can arrive after the replayed run.finished). */
  endedStreams?: Record<string, true>;
  /** Text that was still streaming when its run ended (Stop, interrupt, failure, or the card left running): kept as a
   * finished, interrupted row in that run, as v1 republishes a cut-off reply with its text so far and status interrupted
   * (apps/server/src/orchestration-v2/Adapters/ClaudeAssistantEvent.ts:29-52, ClaudeAdapterV2.ts:7838 @916b5ccc1b2).
   * The host's own item.completed for the id replaces it (lane E files the cut text as an interrupted item). */
  settledStreams?: Record<string, SettledStream>;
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
export interface ToolOutput { kind: ToolOutputKind; text: string; base?: number; rev?: number }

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
  if (frame.replace === true || frame.offset === 0) return { base: frame.offset, text: frame.text };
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
  return { ...state, threads: { ...state.threads, [threadId]: f(cur) } };
}

/** The state without one thread's tool output (or one item of it); the same object when there is none. */
export function dropToolOutput(state: HostState, threadId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs || (itemId !== undefined && outputs[itemId] === undefined)) return state;
  const { [threadId]: _thread, ...rest } = state.toolOutput;
  if (itemId === undefined) return { ...state, toolOutput: rest };
  const { [itemId]: _item, ...items } = outputs;
  return { ...state, toolOutput: Object.keys(items).length > 0 ? { ...rest, [threadId]: items } : rest };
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

/** True when these lines finish the item (item.completed under its id). Called once per new streamed item. */
function completedIn(lines: ReadonlyArray<LogLine>, itemId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "item.completed" && l.item.id === itemId) return true;
  }
  return false;
}

/** Who owns a stream that starts now, from the end of these lines: the open run's id; null when the last run line ends
 * a run (run.finished, or a checkpoint with no active run), so the stream belongs to an ended run; undefined when the
 * lines say nothing about runs. Scans back to the last run line only; called once per streamed item. */
export function streamOwnerOf(lines: ReadonlyArray<LogLine>): string | null | undefined {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "run.finished") return null;
    if (l.type === "run.started") return l.runId;
    if (l.type === "checkpoint") return l.fold.activeRunId ?? null;
  }
  return undefined;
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
        const cards = Object.fromEntries(Object.entries(state.cards).filter(([, card]) => card.machine?.nodeId !== nodeId));
        const remotes = state.cardCursor?.remotes?.filter((r) => r.nodeId !== nodeId);
        const cardCursor = state.cardCursor === null ? null : { epoch: state.cardCursor.epoch, cardSeq: state.cardCursor.cardSeq, ...(remotes && remotes.length > 0 ? { remotes } : {}) };
        const machinesReplaying = [...(state.machinesReplaying ?? []).filter((id) => id !== nodeId), nodeId];
        return none({ ...state, cards, cardCursor, cardsResets, machinesReplaying });
      }
      return none({ ...state, cards: {}, bots: {}, cardsCaughtUp: false, cardCursor: null, cardsResets, machinesReplaying: [] });
    }
    case "card_changed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const prev = state.cards[frame.card.id];
      if (prev && prev.cardSeq > frame.card.cardSeq) return none(state);
      const cards = { ...state.cards, [frame.card.id]: presentFenced(frame.card) };
      const view = state.threads[frame.card.id];
      // The run ended: the host may have cleared its running set without a line (interrupt, session drop).
      // needs_you keeps them: an approval or question opens while the run (and the tool awaiting it) is still live,
      // and the host does not resend the start after the answer (review P1 on a273536).
      if (view && cardEndsLive(frame.card)) {
        const ended = endLiveRows(view, frame.card);
        if (ended !== view) return none({ ...state, cards, threads: { ...state.threads, [frame.card.id]: ended } });
      }
      return none({ ...state, cards });
    }
    case "card_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
      const { [frame.threadId]: _gone, ...rest } = state.cards;
      return none({ ...state, cards: rest });
    }
    case "cards_caught_up":
      if (frame.subId !== state.cardsSubId) return none(state);
      return none({ ...state, cardsCaughtUp: true, cardCursor: frame.cursor, machinesReplaying: [] });
    case "bot_changed":
      if (frame.subId !== state.cardsSubId) return none(state);
      return none({ ...state, bots: { ...state.bots, [frame.bot.botId]: frame.bot } });
    case "bot_removed": {
      if (frame.subId !== state.cardsSubId) return none(state);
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
      const updated = withThread(state, frame.threadId, (v) => {
        // In order (the live stream and a replay): append; only an out-of-order line pays for the merge and sort.
        const last = v.lines[v.lines.length - 1];
        const lines = !last || line.seq > last.seq ? [...v.lines, line] : mergeLines(v.lines, [line]);
        const next: ThreadView = { ...v, lines };
        if (line.type === "checkpoint") {
          // Replay after a reset starts here; earlier lines are only reachable by read_page.
          if (v.lines.length === 0) next.hasOlder = line.seq > 1;
          next.checkpointFold = line.fold;
          next.nativeAgents = line.fold.nativeAgents;
          next.nativeAgentsTruncated = line.fold.nativeAgentsTruncated;
          next.nativeAgentsFrom = line.fold.nativeAgentsFrom;
        }
        if (line.type === "item.completed" && next.running[line.item.id] !== undefined) {
          const { [line.item.id]: _started, ...rest } = next.running;
          next.running = rest;
        }
        if (line.type === "run.finished" && Object.keys(next.running).length > 0) {
          // Only that run's rows: a run.finished that arrives late must not end a newer run's (G12 pair review P2).
          const kept = Object.fromEntries(Object.entries(next.running).filter(([, started]) => started.runId !== line.runId));
          if (Object.keys(kept).length !== Object.keys(next.running).length) next.running = kept;
        }
        if (line.type === "item.completed" && next.streaming[line.item.id] !== undefined) {
          const { [line.item.id]: _done, ...rest } = next.streaming;
          const { [line.item.id]: _kind, ...kinds } = next.streamKinds;
          next.streaming = rest;
          next.streamKinds = kinds;
          if (next.streamRuns) { const { [line.item.id]: _run, ...runs } = next.streamRuns; next.streamRuns = runs; }
        }
        if (line.type === "item.completed" && next.settledStreams?.[line.item.id] !== undefined) {
          // The host's own item for a settled stream replaces the kept text.
          const { [line.item.id]: _kept, ...kept } = next.settledStreams;
          next.settledStreams = kept;
        }
        if (line.type === "run.started" && next.streamRuns && Object.values(next.streamRuns).includes(null)) {
          // A stream that began before any run line is the starting run's (its start line came after the first delta).
          next.streamRuns = Object.fromEntries(Object.entries(next.streamRuns).map(([id, r]) => [id, r ?? line.runId]));
        }
        if (line.type === "run.finished" && next.streamRuns) {
          // Gap G12: whatever of this run still streams ends with it (no live row after the run's end), and later text for
          // it is dropped.
          const ended = Object.keys(next.streamRuns).filter((id) => next.streamRuns![id] === line.runId);
          return settleStreams(next, ended, line.at);
        }
        return next;
      });
      return none(line.type === "item.completed" ? dropToolOutput(updated, frame.threadId, line.item.id) : updated);
    }
    case "thread_caught_up": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, caughtUp: true, cursor: frame.cursor,
        nativeAgents: frame.nativeAgents ?? v.checkpointFold?.nativeAgents,
        nativeAgentsTruncated: frame.nativeAgentsTruncated ?? v.checkpointFold?.nativeAgentsTruncated,
        nativeAgentsFrom: frame.nativeAgentsFrom ?? v.checkpointFold?.nativeAgentsFrom,
      })));
    }
    case "page": {
      const t = state.threads[frame.threadId];
      if (!t || t.pageReqId !== frame.reqId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({
        ...v, lines: mergeLines(frame.lines, v.lines), hasOlder: frame.hasMore, pageReqId: null,
      })));
    }
    case "item_started": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      // Its item.completed already arrived (a start replayed late): the finished item wins.
      if (t.lines.some((l) => l.type === "item.completed" && l.item.id === frame.item.id)) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, running: { ...v.running, [frame.item.id]: frame.item } })));
    }
    case "text_append": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const output = state.toolOutput[frame.threadId]?.[frame.itemId];
      if (output !== undefined || isToolOutputKind(frame.streamKind)) {
        // Tool output: kept beside the thread view (see HostState.toolOutput) as the host keeps it, a bounded tail for
        // command output (base: what is not kept, shown as v1's "Earlier output not shown").
        // An item that already finished (its item.completed is in the view, which dropped its output, or its run ended)
        // never gets a live entry again: a late snapshot would otherwise win over the logged final output until reload
        // (G12 pair review P1). Checked only when the frame would make a new entry, once per tool item.
        if (output === undefined && (t.endedStreams?.[frame.itemId] || completedIn(t.lines, frame.itemId))) return none(state);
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
      // G12: text for a stream whose run ended is dropped (no resync, no live row).
      if (t.endedStreams?.[frame.itemId]) return none(state);
      const have = t.streaming[frame.itemId] ?? "";
      // The item's first delta fixes its kind; a resync snapshot (offset 0) keeps the kind already known.
      const kinds = (v: ThreadView) => ({ ...v.streamKinds, [frame.itemId]: v.streamKinds[frame.itemId] ?? frame.streamKind ?? "assistant_text" });
      if (frame.replace === true || frame.offset === 0) {
        // A snapshot (the item's first delta, a resync answer or a replace: the whole stream, since only command output is
        // ever cut by the host) ties the item to the run open now. A snapshot that arrives after its run already ended (a
        // reconnect sends snapshots after the replayed lines) is dropped, and so is its later text. An item the log already
        // finished is never live again: the host files a cut stream as item.completed before its run.finished (lane E),
        // and a reconnect's snapshot taken before the replay can name it after a newer run started.
        const known = t.streamRuns?.[frame.itemId];
        const owner = known !== undefined ? known : streamOwnerOf(t.lines);
        if (known === undefined && (owner === null || completedIn(t.lines, frame.itemId))) {
          return none(withThread(state, frame.threadId, (v) => ({ ...v, endedStreams: { ...v.endedStreams, [frame.itemId]: true } })));
        }
        return none(withThread(state, frame.threadId, (v) => ({
          ...v, streaming: { ...v.streaming, [frame.itemId]: frame.text }, streamKinds: kinds(v),
          streamRuns: { ...v.streamRuns, [frame.itemId]: known ?? owner ?? null },
        })));
      }
      // Text for an item with no live copy whose item.completed is logged: it finished, so no resync (G12 pair review).
      if (t.streaming[frame.itemId] === undefined && completedIn(t.lines, frame.itemId)) return none(state);
      const next = appendStream({ base: 0, text: have }, { text: frame.text, offset: frame.offset });
      if (next === "resync") return { state, outgoing: [{ type: "resync_item", subId: frame.subId, itemId: frame.itemId }] };
      if (next === "same") return none(state);
      return none(withThread(state, frame.threadId, (v) => ({ ...v, streaming: { ...v.streaming, [frame.itemId]: next.text }, streamKinds: kinds(v) })));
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
    case "command_result":
      return none(state);
    default:
      // Future host frames and feeds not yet consumed by this UI are ignored.
      return none(state);
  }
}

// ---------------------------------------------------------------- derived views

export interface TranscriptUser { kind: "user"; key: string; inputId: string; text: string; at: string; clientRequestId: string; source: "user" | "system" | "child" }
export interface TranscriptBot { kind: "bot"; key: string; text: string; at: string; streaming: boolean }
export interface WorkStep { key: string; verb: string; detail: string; extra?: string; status: TurnItem["status"] }
export interface TranscriptWork { kind: "work"; key: string; runId: string; startedAt: string; finishedAt: string | null; outcome: string | null; steps: WorkStep[] }
export interface TranscriptChild { kind: "child"; key: string; childThreadId: string; task: string; at: string; reported: { status: string; summary: string; at: string } | null }
/** One quiet line per ask (structure/70): "waiting" until request.resolved, then the answer. */
export interface TranscriptAsk { kind: "ask"; key: string; requestId: string; summary: string; at: string; answer: string | null }
export type TranscriptEntry = TranscriptUser | TranscriptBot | TranscriptWork | TranscriptChild | TranscriptAsk;
export { askAnswer } from "./askAnswer.ts";


/** An input the host admitted to start the next run; clientRequestId keys its row like the outbox row it replaces. */
export interface StartingInput extends QueuedInput { clientRequestId: string; at: string }

export interface DerivedThread {
  entries: TranscriptEntry[];
  openRequests: RequestOpened[];
  /** Inputs accepted but not delivered that the host reports waiting, in queue order (v1 queue parity). Only these
   * render as queue rows. */
  queued: QueuedInput[];
  /** Inputs the host admitted to start the next run right away (input.accepted startsRun, not withdrawn) that no run
   * carries yet: the start of the next run, never queue rows (v1 shows them as its optimistic user message). */
  starting: StartingInput[];
  activeRunId: string | null;
  activeRunStartedAt: string | null;
  /** clientRequestIds seen in input.accepted (settles outbox entries). */
  acceptedClientRequestIds: Set<string>;
  lastRun: { startedAt: string; finishedAt: string | null; outcome: string | null } | null;
  /** Waiting approval_request / user_input_request items by requestId (the choices to render). */
  requestItems: Record<string, TurnItem>;
}

function toolStep(item: TurnItem): WorkStep | null {
  const base = { key: item.id, status: item.status };
  if (!isKnownTurnItem(item)) return { ...base, verb: "Item", detail: item.title ?? item.type };
  switch (item.type) {
    case "command_execution": {
      const failing = item.outputIndicatesFailure || (item.exitCode !== undefined && item.exitCode !== 0);
      return { ...base, verb: "Ran", detail: item.title ?? item.input, ...(failing ? { extra: "failed" } : {}) };
    }
    case "file_change": {
      const diff = item.additions !== undefined || item.deletions !== undefined
        ? `+${item.additions ?? 0} −${item.deletions ?? 0}` : undefined;
      return { ...base, verb: "Edited", detail: item.fileName, ...(diff ? { extra: diff } : {}) };
    }
    case "web_search":
      return { ...base, verb: "Searched", detail: item.title ?? (item.patterns ?? []).join(", ") };
    case "dynamic_tool":
      return { ...base, verb: item.toolName ?? "Tool", detail: item.toolSummary ?? item.title ?? "" };
    case "subagent":
      return { ...base, verb: "Started", detail: item.title ?? item.prompt };
    default:
      return null;
  }
}

export interface SettledStream { readonly text: string; readonly kind: ContentStreamKind; readonly runId: string | null; readonly at: string }

/** Settles these streams of a view: their text so far becomes a finished row (settledStreams), and later text for them
 * is dropped (endedStreams). Gap G12. */
export function settleStreams(view: ThreadView, ids: ReadonlyArray<string>, at: string): ThreadView {
  if (ids.length === 0) return view;
  const streaming = { ...view.streaming }; const kinds = { ...view.streamKinds }; const runs = { ...view.streamRuns };
  const gone = { ...view.endedStreams }; const settled = { ...view.settledStreams };
  for (const id of ids) {
    const text = streaming[id];
    if (text !== undefined && text.length > 0) settled[id] = { text, kind: kinds[id] ?? "assistant_text", runId: runs[id] ?? null, at };
    delete streaming[id]; delete kinds[id]; delete runs[id]; gone[id] = true;
  }
  return { ...view, streaming, streamKinds: kinds, streamRuns: runs, endedStreams: gone, settledStreams: settled };
}

/** A view once its card says no run is live (idle, queued, failed): tool rows stop running (P3-R) and text still
 * streaming settles (G12). The host may end a run without a line the client sees first (interrupt, session drop). */
export function endLiveRows(view: ThreadView, card: Pick<ThreadCard, "appliedSeq" | "updatedAt">): ThreadView {
  const streams = Object.keys(view.streaming);
  const running = Object.keys(view.running);
  if (running.length === 0 && streams.length === 0) return view;
  // Cards and thread lines arrive on separate subscriptions, so a card can be older than the thread's newest run: it
  // ends only rows of runs it has applied (their run.started seq at or below card.appliedSeq). A row with no known run
  // ends only when the card has applied every line this view holds (G12 review P1 on 12649e8).
  const lastSeq = view.lines.at(-1)?.seq ?? 0;
  const applied = (runId: string | null | undefined) => {
    if (!runId) return card.appliedSeq >= lastSeq;
    const started = runStartSeqOf(view.lines, runId);
    return started !== null ? started <= card.appliedSeq : card.appliedSeq >= lastSeq;
  };
  const endedStreams = streams.filter((id) => applied(view.streamRuns?.[id]));
  const keptRunning = Object.fromEntries(Object.entries(view.running).filter(([, item]) => !applied(item.runId)));
  if (endedStreams.length === 0 && Object.keys(keptRunning).length === running.length) return view;
  return settleStreams({ ...view, running: keptRunning }, endedStreams, card.updatedAt);
}
/** The seq of a run's run.started line in these lines, or null when it is not among them. */
function runStartSeqOf(lines: ReadonlyArray<LogLine>, runId: string): number | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "run.started" && l.runId === runId) return l.seq;
  }
  return null;
}
export const cardEndsLive = (card: Pick<ThreadCard, "status">): boolean => card.status === "idle" || card.status === "queued" || card.status === "failed";

/** What a fenced thread's notice says (lane C C5-3: the host stopped writing it after a failed log write). */
export const FENCED_TEXT = "This thread stopped writing. Restart GOAT to continue.";

/** A fenced card as every surface should read it (lane C C5-3): stopped (failed) with nothing waiting on the person,
 * whatever its possibly stale fields say; fenced stays on it. Other cards are returned as they are. */
export function presentFenced(card: ThreadCard): ThreadCard {
  if (card.fenced === undefined || card.fenced === null) return card;
  if (card.status === "failed" && card.needsYou === null && !card.openAsks && !card.openResends) return card;
  const { openAsks: _asks, openResends: _resends, ...rest } = card;
  return { ...rest, status: "failed", needsYou: null };
}

/** A fenced thread's transcript (lane C C5-3): its open run ends where the log stops, nothing is queued, starting or
 * waiting on the person, and no text streams. */
export function stoppedThread(d: DerivedThread, at: string): DerivedThread {
  return {
    ...d,
    entries: d.entries
      .filter((e) => !(e.kind === "bot" && e.streaming))
      .map((e) => (e.kind === "work" && e.finishedAt === null ? { ...e, finishedAt: at, outcome: "unknown" }
        : e.kind === "ask" && e.answer === null ? { ...e, answer: "not answered" } : e)),
    openRequests: [],
    queued: [],
    starting: [],
    activeRunId: null,
    activeRunStartedAt: null,
    requestItems: {},
  };
}

export function deriveThread(view: ThreadView | undefined): DerivedThread {
  const out: DerivedThread = {
    entries: [], openRequests: [], queued: [], starting: [], activeRunId: null, activeRunStartedAt: null,
    acceptedClientRequestIds: new Set(), lastRun: null, requestItems: {},
  };
  if (!view) return out;
  // Each open request with the time it was opened (a request.opened line's at). A checkpoint's fold carries no time, so a
  // request first seen there keeps the earlier time if known, else the checkpoint's (inbox and dock order, structure/71 §4).
  const requests = new Map<string, RequestOpened & { readonly at?: string }>();
  const asks = new Map<string, TranscriptAsk>();
  const ask = (r: RequestOpened, at: string) => {
    if (asks.has(r.requestId)) return;
    const a: TranscriptAsk = { kind: "ask", key: `ask-${r.requestId}`, requestId: r.requestId, summary: r.summary.split("\n")[0] ?? "", at, answer: null };
    asks.set(r.requestId, a);
    out.entries.push(a);
  };
  // A request with no run (an engine's runless ask) carries its waiting item itself (RequestOpened.item).
  const ownItem = (r: RequestOpened) => {
    if (r.item && (r.item.type === "approval_request" || r.item.type === "user_input_request")) out.requestItems[r.requestId] = r.item;
  };
  // Queue state: start from the checkpoint fold, then fold later lines.
  let queue: QueuedInput[] = [];
  // Host-reported starts (fold startingInputIds, input.accepted startsRun) not withdrawn by input.changed.
  let starting = new Set<string>();
  const delivered = new Set<string>();
  const accepted = new Map<string, { text: string; at: string; clientRequestId: string; source: TranscriptUser["source"] }>();
  const shown = new Set<string>();
  const works = new Map<string, TranscriptWork>();
  const children = new Map<string, TranscriptChild>();
  const fold = view.checkpointFold;
  const firstSeq = view.lines[0]?.seq ?? 0;
  const settledShown = new Set<string>();
  for (const line of view.lines) {
    if (line.type === "checkpoint") {
      // A checkpoint carries the fold as of its seq; it replaces anything folded so far for these fields.
      queue = [...line.fold.queuedInputs];
      starting = new Set(line.fold.startingInputIds ?? []);
      // Replay starts here, so inputs accepted earlier are known only from the fold: a queued one may start a later
      // run, a steered one already reached the active run.
      for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? [])]) {
        if (!accepted.has(q.inputId)) accepted.set(q.inputId, { text: q.text, at: line.at, clientRequestId: "", source: q.source.kind });
      }
      for (const q of line.fold.steeredInputs ?? []) delivered.add(q.inputId);
      for (const r of line.fold.openRequests) { requests.set(r.requestId, { ...r, at: requests.get(r.requestId)?.at ?? line.at }); ask(r, line.at); ownItem(r); }
      out.activeRunId = line.fold.activeRunId;
      continue;
    }
    switch (line.type) {
      case "input.accepted": {
        const source = line.from.kind;
        accepted.set(line.inputId, { text: line.text, at: line.at, clientRequestId: line.clientRequestId, source });
        out.acceptedClientRequestIds.add(line.clientRequestId);
        if (line.startsRun === true && !queue.some((q) => q.inputId === line.inputId)) starting.add(line.inputId);
        if (!queue.some((q) => q.inputId === line.inputId)) {
          queue.push({ inputId: line.inputId, text: line.text, mode: line.mode, source: line.from, ...(line.attachments ? { attachments: line.attachments } : {}) });
        }
        break;
      }
      case "input.changed": {
        if (line.startsRun === false || line.cancelled) starting.delete(line.inputId);
        const i = queue.findIndex((q) => q.inputId === line.inputId);
        if (i < 0) break;
        if (line.cancelled) { queue.splice(i, 1); break; }
        const q = { ...queue[i]! };
        if (line.text !== undefined) { q.text = line.text; const a = accepted.get(q.inputId); if (a) a.text = line.text; }
        if (line.mode !== undefined) q.mode = line.mode;
        queue.splice(i, 1);
        const pos = line.position !== undefined ? Math.max(0, Math.min(line.position, queue.length)) : i;
        queue.splice(pos, 0, q);
        break;
      }
      case "input.delivered":
        if (line.outcome === "accepted") delivered.add(line.inputId);
        break;
      case "run.started": {
        out.activeRunId = line.runId;
        out.activeRunStartedAt = line.at;
        for (const id of line.inputIds) delivered.add(id);
        works.set(line.runId, { kind: "work", key: `work-${line.runId}`, runId: line.runId, startedAt: line.at, finishedAt: null, outcome: null, steps: [] });
        break;
      }
      case "run.finished": {
        if (out.activeRunId === line.runId) { out.activeRunId = null; out.activeRunStartedAt = null; }
        const w = works.get(line.runId);
        if (w) { w.finishedAt = line.at; w.outcome = line.outcome; out.lastRun = { startedAt: w.startedAt, finishedAt: line.at, outcome: line.outcome }; }
        // G12: an answer cut off when this run ended keeps its text, as a finished line inside the run.
        for (const [id, st] of Object.entries(view.settledStreams ?? {})) {
          if (st.runId !== line.runId || st.kind !== "assistant_text" || settledShown.has(id)) continue;
          settledShown.add(id);
          out.entries.push({ kind: "bot", key: "settled-" + id, text: st.text, at: line.at, streaming: false });
        }
        break;
      }
      case "item.completed": {
        const item = line.item;
        if (isKnownTurnItem(item) && (item.type === "approval_request" || item.type === "user_input_request")) {
          out.requestItems[item.requestId] = item;
          break;
        }
        if (isKnownTurnItem(item) && item.type === "assistant_message") {
          out.entries.push({ kind: "bot", key: item.id, text: item.text, at: line.at, streaming: false });
        } else {
          const step = toolStep(item);
          const w = works.get(line.runId);
          if (step && w) {
            if (!out.entries.includes(w)) out.entries.push(w);
            w.steps.push(step);
          }
        }
        break;
      }
      case "request.opened":
        requests.set(line.requestId, line);
        ask(line, line.at);
        ownItem(line);
        break;
      case "request.resolved": {
        const a = asks.get(line.requestId);
        if (a) a.answer = askAnswer(requests.get(line.requestId), line);
        requests.delete(line.requestId);
        break;
      }
      case "child.started": {
        const c: TranscriptChild = { kind: "child", key: `child-${line.childThreadId}`, childThreadId: line.childThreadId, task: line.task, at: line.at, reported: null };
        children.set(line.childThreadId, c);
        out.entries.push(c);
        break;
      }
      case "child.reported": {
        const c = children.get(line.childThreadId);
        if (c) c.reported = { status: line.status, summary: line.summary, at: line.at };
        break;
      }
      default:
        break;
    }
    // A user/system input shows in the transcript once it reached a run.
    for (const [id, a] of accepted) {
      if (!shown.has(id) && delivered.has(id)) {
        shown.add(id);
        queue = queue.filter((q) => q.inputId !== id);
        const entry: TranscriptUser = { kind: "user", key: id, inputId: id, text: a.text, at: a.at, clientRequestId: a.clientRequestId, source: a.source };
        out.entries.push(entry);
      }
    }
  }
  if (fold && firstSeq > 0 && view.lines.every((l) => l.type !== "checkpoint")) {
    queue = [...fold.queuedInputs];
    starting = new Set(fold.startingInputIds ?? []);
  }
  // Streaming text for unfinished items goes last, as a live bot entry.
  out.entries.push(...streamingEntries(view));
  out.openRequests = [...requests.values()];
  const waiting = queue.filter((q) => !delivered.has(q.inputId));
  out.queued = waiting.filter((q) => !starting.has(q.inputId));
  out.starting = waiting.filter((q) => starting.has(q.inputId)).map((q) => {
    const a = accepted.get(q.inputId);
    return { ...q, clientRequestId: a?.clientRequestId || q.inputId, at: a?.at ?? "" };
  });
  // Settled text whose run line is not in these lines (an older page, or the card ended the run first) goes last.
  for (const [id, st] of Object.entries(view.settledStreams ?? {})) {
    if (settledShown.has(id) || st.kind !== "assistant_text") continue;
    out.entries.push({ kind: "bot", key: "settled-" + id, text: st.text, at: st.at, streaming: false });
  }
  return out;
}

/** Live bot entries for unfinished answer text (deriveThread puts them last). Only answer text is the bot speaking;
 * reasoning, plans and command output are work. */
export function streamingEntries(view: Pick<ThreadView, "streaming" | "streamKinds">): TranscriptEntry[] {
  const out: TranscriptEntry[] = [];
  for (const [itemId, text] of Object.entries(view.streaming)) {
    if ((view.streamKinds[itemId] ?? "assistant_text") !== "assistant_text") continue;
    out.push({ kind: "bot", key: "stream-" + itemId, text, at: "", streaming: true });
  }
  return out;
}

// ---------------------------------------------------------------- roster

export type BotState = "needs-you" | "working" | "idle";
export interface BotRowData {
  botId: string;
  threadId: string | null;
  name: string;
  purpose: string;
  face: BotProfile["face"] | null;
  role: "main" | "member";
  state: BotState;
  line: string;
  updatedAt: string | null;
  card: ThreadCard | null;
}

export function botRows(state: HostState): BotRowData[] {
  const cardsByBot = new Map<string, ThreadCard>();
  for (const c of Object.values(state.cards)) if (c.kind === "bot" && c.botId) cardsByBot.set(c.botId, c);
  const ids = new Set<string>([...Object.keys(state.bots), ...cardsByBot.keys()]);
  const rows: BotRowData[] = [];
  for (const botId of ids) {
    const bot = state.bots[botId];
    const card = (bot ? state.cards[bot.sessionThreadId] : undefined) ?? cardsByBot.get(botId) ?? null;
    const st: BotState = card?.status === "needs_you" ? "needs-you" : card?.status === "running" || card?.status === "queued" ? "working" : "idle";
    rows.push({
      botId,
      threadId: bot?.sessionThreadId ?? card?.id ?? null,
      name: bot?.name ?? card?.title ?? botId,
      purpose: bot?.purpose ?? "",
      face: bot?.face ?? null,
      role: bot?.role ?? (botId === "main" ? "main" : "member"),
      state: st,
      line: card?.needsYou?.summary ?? card?.latestAnswerExcerpt ?? "",
      updatedAt: card?.updatedAt ?? null,
      card,
    });
  }
  return rows;
}

/** Worker threads started by a thread (cards whose parent is that thread), newest first. */
export function workerThreads(state: HostState, parentThreadId: string): ThreadCard[] {
  return Object.values(state.cards)
    .filter((c) => c.parent?.threadId === parentThreadId && !c.archivedAt)
    .sort((a, b) => (a.status === "running" ? -1 : 0) - (b.status === "running" ? -1 : 0) || b.updatedAt.localeCompare(a.updatedAt));
}
