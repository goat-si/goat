// Pure folds over host frames (structure/30_wire.md, crates/goat2-contracts subscribe.rs + log.rs).
// No I/O here: HostClient feeds frames in and sends whatever `apply` asks for (resync_item).
import type {
  BotProfile, CardCursor, ClientFrame, Fold, HostFrame, LogLine, QueuedInput, RequestOpened, ThreadCard,
  ThreadCursor, TurnItem, ContentStreamKind, ThreadTokenUsageSnapshot, NativeAgentSummary, PullRequestRef, PullRequestDetail,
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
}

export interface HostState {
  pullRequests: Record<string, PullRequestState>;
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

export interface PullRequestState {
  threadId: string;
  subId: string;
  status: "loading" | "ready" | "unavailable" | "error";
  detail?: PullRequestDetail;
}
/** Collision-free key for a thread and the complete public PR identity. */
export const pullRequestKey = (threadId: string, ref: PullRequestRef): string => JSON.stringify([threadId, ref.host, ref.repository, ref.number]);
export function removePullRequestSubscription(state: HostState, subId: string): HostState {
  const entries = Object.entries(state.pullRequests).filter(([, value]) => value.subId !== subId);
  return entries.length === Object.keys(state.pullRequests).length ? state : { ...state, pullRequests: Object.fromEntries(entries) };
}
export function startPullRequestSubscription(state: HostState, threadId: string, ref: PullRequestRef, subId: string): HostState {
  const clean = removePullRequestSubscription(state, subId);
  return { ...clean, pullRequests: { ...clean.pullRequests, [pullRequestKey(threadId, ref)]: { threadId, subId, status: "loading" } } };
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

/** Marks one item's live output (or every live output of the thread) finished under runId, keeping it as the row's copy
 * while the log has none; the oldest finished ones past FINISHED_OUTPUTS_KEPT go. */
export function finishToolOutput(state: HostState, threadId: string, runId: string, itemId?: string): HostState {
  const outputs = state.toolOutput[threadId];
  if (!outputs) return state;
  const ids = (itemId === undefined ? Object.keys(outputs) : [itemId]).filter((id) => outputs[id] !== undefined && outputs[id]!.finishedRunId === undefined);
  if (ids.length === 0) return state;
  const items: Record<string, ToolOutput> = { ...outputs };
  for (const id of ids) items[id] = { ...items[id]!, finishedRunId: runId };
  const finished = Object.keys(items).filter((id) => items[id]!.finishedRunId !== undefined);
  for (const id of finished.slice(0, Math.max(0, finished.length - FINISHED_OUTPUTS_KEPT))) delete items[id];
  return { ...state, toolOutput: { ...state.toolOutput, [threadId]: items } };
}

/** Whether a finished item's line holds its output: inline, or in a blob (data rule 2026-12-01, ItemCompleted.blob). */
function outputPersisted(line: { readonly item: TurnItem; readonly blob?: unknown }): boolean {
  return typeof (line.item as { output?: unknown }).output === "string" || (line.blob !== undefined && line.blob !== null);
}

function newestRunId(lines: ThreadView["lines"]): string | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "run.started") return l.runId;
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
  cardsSubId: null, cardsCaughtUp: false, cardCursor: null, cards: {}, bots: {}, threads: {}, toolOutput: {}, pullRequests: {},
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

/** P5-W: the thread's workspace preparation failed. No run exists, and the waiting input starts none until a retry (v1 run
 * status failed), so nothing about the thread shows running. */
export const preparationFailed = (card: Pick<ThreadCard, "workspace"> | null | undefined): boolean => card?.workspace?.preparation === "failed";
/** True when a card status means no run is currently live (needs_you keeps live run items). */
export function isEndedCardStatus(status: ThreadCard["status"]): boolean {
  return status === "idle" || status === "queued" || status === "failed";
}

/** The newest run.started's runId in these lines, or the given runId when none started (its own start never arrived). */
function newestRunStartedOf(lines: ReadonlyArray<LogLine>, fallback: string): string {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "run.started") return l.runId;
  }
  return fallback;
}

/** True when a card has applied this thread's newest run start (its run.started seq at or below card.appliedSeq), or,
 * with no run start in the lines held, every line held. Cards and thread lines travel on separate subscriptions, so an
 * ended card can be older than the run streaming now (lane E's G12 review P1 on 8a5139c). */
/** Whether a completion of run runId belongs to the thread's newest run (or no run start is held): only then does it end
 * the live stream and tool output, which are always the newest run's. A late completion of an older run whose engine
 * reused the item id leaves them (owner P1 2026-11-30). */
function completesNewestRun(lines: ThreadView["lines"], runId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "run.started") return l.runId === runId;
  }
  return true;
}

/** Whether the newest run already completed itemId (a live frame is always the newest run's; an earlier run's completion
 * of the same id is another item, owner P1 2026-11-30). With no run start held, any completion counts. */
function completedInNewestRun(lines: ThreadView["lines"], itemId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i]!;
    if (l.type === "item.completed" && l.item.id === itemId) return true;
    if (l.type === "run.started") return false;
  }
  return false;
}

function cardPassedNewestRun(view: ThreadView, card: Pick<ThreadCard, "appliedSeq">): boolean {
  for (let i = view.lines.length - 1; i >= 0; i--) {
    const l = view.lines[i]!;
    if (l.type === "run.started") return card.appliedSeq >= l.seq;
  }
  return card.appliedSeq >= (view.lines.at(-1)?.seq ?? 0);
}

/** Clears transient live state (running items, partial streaming text, tool output) for an ended thread run, when the
 * ended card has applied the thread's newest run (else the live state is a newer run's and stays). */
// A native child can start another turn after its parent run ends, using the same item id.
function reopenedNative(item: TurnItem, lines: ThreadView["lines"]): boolean {
  if (!isKnownTurnItem(item) || item.type !== "subagent" || item.origin !== "provider_native" || item.status !== "running") return false;
  const completion = [...lines].reverse().find((line) => line.type === "item.completed" && line.item.id === item.id);
  if (!completion || completion.type !== "item.completed" || !isKnownTurnItem(completion.item) || completion.item.type !== "subagent" || completion.item.origin !== "provider_native" || completion.item.runId !== item.runId || completion.item.driver !== item.driver || completion.item.subagentId !== item.subagentId) return false;
  return Date.parse(item.updatedAt) > Date.parse(completion.item.updatedAt);
}

export function clearEndedThreadTransient(state: HostState, threadId: string, card: Pick<ThreadCard, "appliedSeq">): HostState {
  const view = state.threads[threadId];
  if (view && !cardPassedNewestRun(view, card)) return state;
  let next = state;
  if (
    view &&
    (Object.keys(view.running).length > 0 ||
      Object.keys(view.streaming).length > 0 ||
      Object.keys(view.streamKinds).length > 0)
  ) {
    next = {
      ...next,
      threads: { ...next.threads, [threadId]: { ...view, running: Object.fromEntries(Object.entries(view.running).filter(([, item]) => reopenedNative(item, view.lines))), streaming: {}, streamKinds: {} } },
    };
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

/** Apply one host frame. Frames for a subscription that is not current are ignored. */
export function apply(state: HostState, frame: HostFrame): ApplyResult {
  const none = (s: HostState): ApplyResult => ({ state: s, outgoing: [] });
  if (frame.type === "pr_changed" || (frame.type === "error" && frame.subId !== undefined && Object.values(state.pullRequests).some((pr) => pr.subId === frame.subId))) {
    const entry = Object.entries(state.pullRequests).find(([, value]) => value.subId === frame.subId);
    if (!entry) return none(state);
    const [key, current] = entry;
    const next: PullRequestState = frame.type === "pr_changed"
      ? { ...current, status: "ready", detail: frame.pullRequest }
      : { threadId: current.threadId, subId: current.subId, status: frame.code === "not_available" ? "unavailable" : "error" };
    return none({ ...state, pullRequests: { ...state.pullRequests, [key]: next } });
  }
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
      // The run ended: the host may have cleared its running/streaming state without a line (interrupt, session drop).
      // needs_you keeps them: an approval or question opens while the run (and the tool awaiting it) is still live,
      // and the host does not resend the start after the answer (review P1 on a273536).
      if (isEndedCardStatus(frame.card.status)) {
        return none(clearEndedThreadTransient({ ...state, cards }, frame.card.id, frame.card));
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
      return none(dropToolOutput(withThread({ ...state, pullRequests: Object.fromEntries(Object.entries(state.pullRequests).filter(([, pr]) => pr.threadId !== frame.threadId)) }, frame.threadId, (t) => ({ ...emptyThread(t.threadId, t.subId), resetCount: t.resetCount + 1 })), frame.threadId));
    case "thread_event": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      const line = frame.line;
      // A run.finished for a run older than the newest run.started held is late: the newer run is live.
      const lateFinish = line.type === "run.finished" && newestRunStartedOf(t.lines, line.runId) !== line.runId;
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
        // Items are (runId, itemId): an engine may reuse an id in a later run (owner P1 2026-11-30, ACP ids), so a
        // completion ends only its own run's live row and stream.
        const ownRunning = line.type === "item.completed" && next.running[line.item.id] !== undefined && (next.running[line.item.id]!.runId ?? line.runId) === line.runId;
        const ownStream = line.type === "item.completed" && completesNewestRun(next.lines, line.runId);
        if (line.type === "item.completed" && ownRunning) {
          const { [line.item.id]: _started, ...rest } = next.running;
          next.running = rest;
        }
        if (line.type === "run.finished") {
          // Only that run's running rows; a late run.finished (a newer run has started since) leaves the newer run's
          // rows, text and tool output alone (lane E's G12 review P2 on 8a5139c).
          const kept = Object.fromEntries(Object.entries(next.running).filter(([, started]) => started.runId !== line.runId || reopenedNative(started, next.lines)));
          if (Object.keys(kept).length !== Object.keys(next.running).length) next.running = kept;
          if (!lateFinish) {
            if (Object.keys(next.streaming).length > 0) next.streaming = {};
            if (Object.keys(next.streamKinds).length > 0) next.streamKinds = {};
          }
        }
        if (line.type === "item.completed" && ownStream && next.streaming[line.item.id] !== undefined) {
          const { [line.item.id]: _done, ...rest } = next.streaming;
          const { [line.item.id]: _kind, ...kinds } = next.streamKinds;
          next.streaming = rest;
          next.streamKinds = kinds;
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
      })));
    }
    case "page": {
      const t = state.threads[frame.threadId];
      if (!t || t.pageReqId !== frame.reqId) return none(state);
      return none(withThread(state, frame.threadId, (v) => ({
        ...v, lines: mergeLines(frame.lines, v.lines), hasOlder: frame.hasMore, pageReqId: null, pageError: null,
      })));
    }
    case "item_started": {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return none(state);
      // Its item.completed already arrived (a start replayed late): the finished item wins.
      // Its own run's completion only: a later run may reuse the id (owner P1 2026-11-30).
      if (t.lines.some((l) => l.type === "item.completed" && l.item.id === frame.item.id && (frame.item.runId === null || l.runId === frame.item.runId)) && !reopenedNative(frame.item, t.lines)) return none(state);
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
      // The item's first delta fixes its kind; a resync snapshot (offset 0) keeps the kind already known.
      const kinds = (v: ThreadView) => ({ ...v.streamKinds, [frame.itemId]: v.streamKinds[frame.itemId] ?? frame.streamKind ?? "assistant_text" });
      // Streamed text is held whole (only command output is ever cut by the host, base > 0): a replace sets it.
      const next = appendStream(have === undefined ? null : { base: 0, text: have }, { text: frame.text, replace: frame.replace, offset: frame.replace === true ? 0 : frame.offset });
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
      if (frame.reqId) {
        const thread = Object.values(state.threads).find((t) => t.pageReqId === frame.reqId);
        if (thread) return none(withThread(state, thread.threadId, (v) => ({ ...v, pageReqId: null, pageError: frame.message || frame.code })));
      }
      return none(state);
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
  // (runId, itemId): an engine may reuse an item id in a later run (owner P1 2026-11-30).
  const base = { key: item.runId === null ? item.id : item.runId + "/" + item.id, status: item.status };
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
  // Queue state: start from the checkpoint fold, then fold later lines (matching contracts Fold.ts rules).
  let queue: QueuedInput[] = [];
  // Host-reported starts (fold startingInputIds, input.accepted startsRun) not withdrawn by input.changed.
  let starting = new Set<string>();
  // Steers between input.steering and input.delivered {as: steer}.
  const pendingSteers = new Map<string, { readonly runId: string | null; readonly input: QueuedInput }>();
  // Steers accepted by the engine in the active run (a later declined/cancelled steer returns to queue end as followup).
  const steeredInputs = new Map<string, QueuedInput>();
  // Ambiguous inputs held behind resend:<runId> requests until request.resolved (resend / dropped).
  const heldByRequest = new Map<string, QueuedInput[]>();
  let activeRunInputs: QueuedInput[] = [];
  let activeRunReachedEngine = false;
  const delivered = new Set<string>();
  const accepted = new Map<string, { text: string; at: string; clientRequestId: string; source: TranscriptUser["source"] }>();
  const shown = new Set<string>();
  const works = new Map<string, TranscriptWork>();
  const children = new Map<string, TranscriptChild>();
  const takeFromQueue = (inputId: string): QueuedInput | undefined => {
    const idx = queue.findIndex((q) => q.inputId === inputId);
    if (idx < 0) return undefined;
    return queue.splice(idx, 1)[0];
  };
  const fallbackInput = (inputId: string): QueuedInput | undefined => {
    const a = accepted.get(inputId);
    if (!a) return undefined;
    return { inputId, text: a.text, mode: "followup", source: { kind: a.source } as QueuedInput["source"] };
  };
  const takePendingSteer = (inputId: string): QueuedInput | undefined => {
    const pending = pendingSteers.get(inputId);
    if (!pending) return undefined;
    pendingSteers.delete(inputId);
    return pending.input;
  };
  // Matches crates/goat2-thread-store/src/fold.rs ensure_resend: ensures resend:<runId> exists in open requests and
  // heldByRequest (covers restart settlement / unknown delivery where no request.opened line was logged).
  const ensureResend = (runId: string, at: string): QueuedInput[] => {
    const requestId = `resend:${runId}`;
    if (!requests.has(requestId)) {
      const synthetic: RequestOpened & { readonly at?: string } = {
        requestId,
        runId,
        itemId: null,
        kind: "resend",
        summary: `Run ${runId} may not have reached the engine. Resend or drop it.`,
        at,
      };
      requests.set(requestId, synthetic);
      ask(synthetic, at);
    }
    let list = heldByRequest.get(requestId);
    if (!list) {
      list = [];
      heldByRequest.set(requestId, list);
    }
    return list;
  };
  const holdForRun = (runId: string, at: string, entry: QueuedInput) => {
    const list = ensureResend(runId, at);
    if (!list.some((item) => item.inputId === entry.inputId)) list.push(entry);
  };
  const fold = view.checkpointFold;
  const firstSeq = view.lines[0]?.seq ?? 0;
  for (const line of view.lines) {
    if (line.type === "checkpoint") {
      // A checkpoint carries the fold as of its seq; it replaces anything folded so far for these fields.
      queue = [...line.fold.queuedInputs];
      starting = new Set(line.fold.startingInputIds ?? []);
      pendingSteers.clear();
      steeredInputs.clear();
      heldByRequest.clear();
      activeRunReachedEngine = line.fold.activeRunReachedEngine;
      // Replay starts here, so inputs accepted earlier are known only from the fold: a queued one may start a later
      // run, a steered one already reached the active run, a pending steer is in flight, a held one awaits resend/drop.
      const heldEntries = line.fold.heldInputs.flatMap((h) => h.inputs);
      for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? []), ...(line.fold.pendingSteers ?? []), ...heldEntries]) {
        if (!accepted.has(q.inputId)) accepted.set(q.inputId, { text: q.text, at: line.at, clientRequestId: "", source: q.source.kind });
      }
      for (const q of line.fold.steeredInputs ?? []) {
        steeredInputs.set(q.inputId, q);
        delivered.add(q.inputId);
      }
      for (const q of line.fold.pendingSteers ?? []) {
        pendingSteers.set(q.inputId, { runId: line.fold.activeRunId, input: q });
      }
      for (const h of line.fold.heldInputs) {
        heldByRequest.set(h.requestId, [...h.inputs]);
      }
      activeRunInputs = line.fold.activeRunInputIds
        .map((id) => queue.find((q) => q.inputId === id) ?? fallbackInput(id))
        .filter((entry): entry is QueuedInput => entry !== undefined);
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
        if (line.cancelled) {
          takeFromQueue(line.inputId);
          pendingSteers.delete(line.inputId);
          steeredInputs.delete(line.inputId);
          break;
        }
        const i = queue.findIndex((q) => q.inputId === line.inputId);
        if (i < 0) break;
        const q = { ...queue[i]! };
        if (line.text !== undefined) { q.text = line.text; const a = accepted.get(q.inputId); if (a) a.text = line.text; }
        if (line.mode !== undefined) q.mode = line.mode;
        queue.splice(i, 1);
        const pos = line.position !== undefined ? Math.max(0, Math.min(line.position, queue.length)) : i;
        queue.splice(pos, 0, q);
        break;
      }
      case "input.steering": {
        starting.delete(line.inputId);
        const entry = takeFromQueue(line.inputId) ?? fallbackInput(line.inputId);
        if (entry) pendingSteers.set(line.inputId, { runId: line.runId, input: entry });
        break;
      }
      case "input.delivered": {
        starting.delete(line.inputId);
        if (line.outcome === "accepted") {
          const entry = line.as === "steer"
            ? (takePendingSteer(line.inputId) ?? takeFromQueue(line.inputId) ?? fallbackInput(line.inputId))
            : (takeFromQueue(line.inputId) ?? fallbackInput(line.inputId));
          if (line.as === "steer" && entry) steeredInputs.set(line.inputId, entry);
          if (line.as !== "steer" && line.runId === out.activeRunId) activeRunReachedEngine = true;
          delivered.add(line.inputId);
        } else if (line.outcome === "refused") {
          activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          takeFromQueue(line.inputId);
          if (line.as === "steer") takePendingSteer(line.inputId);
          steeredInputs.delete(line.inputId);
        } else if (line.outcome === "declined") {
          const carried = activeRunInputs.find((q) => q.inputId === line.inputId);
          activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          if (line.as === "steer") {
            const pending = takePendingSteer(line.inputId);
            if (pending) {
              if (!queue.some((q) => q.inputId === line.inputId)) queue.unshift(pending);
            } else if (!queue.some((q) => q.inputId === line.inputId)) {
              const steered = steeredInputs.get(line.inputId);
              if (steered) {
                steeredInputs.delete(line.inputId);
                delivered.delete(line.inputId);
                queue.push({ ...steered, mode: "followup" });
              }
            }
          } else if (carried) {
            delivered.delete(line.inputId);
            if (!queue.some((q) => q.inputId === line.inputId)) queue.unshift(carried);
          }
        } else {
          // DeliveryOutcome::KnownUnknown | Unknown(_) (fold.rs:451-464): only a steer outcome settles a pending steer.
          const carried = activeRunInputs.find((q) => q.inputId === line.inputId);
          activeRunInputs = activeRunInputs.filter((q) => q.inputId !== line.inputId);
          const entry = line.as === "steer"
            ? (takePendingSteer(line.inputId) ?? takeFromQueue(line.inputId))
            : (takeFromQueue(line.inputId) ?? carried);
          if (entry) holdForRun(line.runId, line.at, entry);
        }
        break;
      }
      case "run.accepted":
        if (line.runId === out.activeRunId) activeRunReachedEngine = true;
        break;
      case "run.started": {
        out.activeRunId = line.runId;
        out.activeRunStartedAt = line.at;
        steeredInputs.clear();
        activeRunReachedEngine = false;
        activeRunInputs = [];
        for (const id of line.inputIds) {
          starting.delete(id);
          const entry = queue.find((q) => q.inputId === id) ?? fallbackInput(id);
          if (entry) activeRunInputs.push(entry);
          delivered.add(id);
        }
        works.set(line.runId, { kind: "work", key: `work-${line.runId}`, runId: line.runId, startedAt: line.at, finishedAt: null, outcome: null, steps: [] });
        break;
      }
      case "run.finished": {
        if (out.activeRunId === line.runId) {
          const runInputs = activeRunInputs;
          const resendOpen = requests.has(`resend:${line.runId}`);
          const isUnknownOutcome =
            line.outcome !== "completed" && line.outcome !== "failed" && line.outcome !== "interrupted";
          if (activeRunReachedEngine) {
            for (const entry of runInputs) takeFromQueue(entry.inputId);
          } else if (isUnknownOutcome || resendOpen) {
            for (const entry of runInputs) {
              const taken = takeFromQueue(entry.inputId) ?? entry;
              holdForRun(line.runId, line.at, taken);
            }
          } else if (runInputs.length > 0) {
            // Matches fold.rs:572-585: a non-unknown run that never reached the engine with no resend request keeps
            // its inputs queued instead of dropping them.
            const restored: QueuedInput[] = [];
            for (const entry of runInputs) {
              delivered.delete(entry.inputId);
              if (!queue.some((q) => q.inputId === entry.inputId)) restored.push(entry);
            }
            if (restored.length > 0) queue = [...restored, ...queue];
          }
          if (isUnknownOutcome) ensureResend(line.runId, line.at);
          if (pendingSteers.size > 0) {
            for (const pending of pendingSteers.values()) {
              holdForRun(line.runId, line.at, pending.input);
            }
            pendingSteers.clear();
          }
          out.activeRunId = null;
          out.activeRunStartedAt = null;
          activeRunInputs = [];
          activeRunReachedEngine = false;
        }
        const w = works.get(line.runId);
        if (w) { w.finishedAt = line.at; w.outcome = line.outcome; out.lastRun = { startedAt: w.startedAt, finishedAt: line.at, outcome: line.outcome }; }
        break;
      }
      case "item.completed": {
        if (line.runId === out.activeRunId) activeRunReachedEngine = true;
        const item = line.item;
        if (isKnownTurnItem(item) && (item.type === "approval_request" || item.type === "user_input_request")) {
          out.requestItems[item.requestId] = item;
          break;
        }
        if (isKnownTurnItem(item) && item.type === "assistant_message") {
          out.entries.push({ kind: "bot", key: line.runId + "/" + item.id, text: item.text, at: line.at, streaming: false });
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
        // Matches fold.rs:497-503: only engine requests (not the host's own resend request) prove the run reached engine.
        if (line.kind !== "resend" && line.runId && line.runId === out.activeRunId) activeRunReachedEngine = true;
        requests.set(line.requestId, line);
        ask(line, line.at);
        ownItem(line);
        break;
      case "request.resolved": {
        const a = asks.get(line.requestId);
        if (a) a.answer = askAnswer(requests.get(line.requestId), line);
        requests.delete(line.requestId);
        const held = heldByRequest.get(line.requestId);
        if (held) {
          heldByRequest.delete(line.requestId);
          if (line.outcome === "resend") {
            const restored: QueuedInput[] = [];
            for (const entry of held) {
              delivered.delete(entry.inputId);
              if (!queue.some((q) => q.inputId === entry.inputId)) restored.push(entry);
            }
            if (restored.length > 0) queue = [...restored, ...queue];
          }
        }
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
    // A queued card whose workspace preparation failed (P5-W) waits for Retry: nothing works on it.
    const st: BotState = card?.status === "needs_you" ? "needs-you" : card?.status === "running" || (card?.status === "queued" && !preparationFailed(card)) ? "working" : "idle";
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
