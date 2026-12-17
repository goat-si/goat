// Thread board store (Cycle 06): one live view per board scope, shared by every component that shows the board (the
// header entry's badge, the overview). The first subscriber starts the watch (subscribe_board, then the first read,
// members and plan), the last one ends it after a short grace. A reconnect resumes after the last seq shown; resync,
// cursor_expired, epoch_mismatch and cursor_ahead start over. Drafts, the hold switch and the plan draft live here
// too, so closing the board or its popover never loses what the person typed.
import { holdThreadPriorityRank } from "@goat2/client-runtime/state/thread-list-priority";
import type { BoardEvent, BoardGoal, BoardMembersResult, BoardMembership, BoardOutcome, BoardUpdate, MachineRef } from "@goat2/contracts-rs";
import {
  BOARD_CATCH_UP_PAGE,
  BOARD_FIRST_PAGE,
  RESYNC_CODES,
  actionableAttention,
  applyRead,
  applyUpdate,
  attentionItems,
  emptyBoardView,
  mergeEvents,
  withReceipt,
  type AttentionItem,
  type BoardView,
} from "./boardModel.ts";
import { boardSourceFor, connectionOpen, newClientRequestId, runBoardAction, subscriptionOf, type BoardFailure, type BoardSource } from "./boardSource.ts";

/** A Quick steer draft for one member. The request id is kept across retries of the same text (no duplicate post). */
export interface SteerDraft {
  readonly text: string;
  readonly clientRequestId: string | null;
  readonly sending: boolean;
  readonly error: string | null;
}

export interface PlanDraft {
  readonly baseRevision: number;
  readonly goal: BoardGoal;
  readonly outcomes: readonly BoardOutcome[];
}

export interface PlanEditState {
  readonly draft: PlanDraft | null;
  readonly saving: boolean;
  /** The plan moved under the draft (plan_conflict): the draft stays, the next save is against the new revision. */
  readonly conflict: boolean;
  readonly error: string | null;
}

export type SeqLookup = { readonly state: "loading" } | { readonly state: "found"; readonly event: BoardEvent } | { readonly state: "unavailable" };

/** An attention item, or one the person already saw that has since resolved, held in place while the board stays open. */
export interface ShownAttention extends AttentionItem {
  readonly held: boolean;
}

/** A Resolve the person started: which conversations it covers and how it ended. */
export interface ResolveState {
  /** Conversations (rootEventId) being resolved right now. */
  readonly pending: ReadonlySet<string>;
  /** The last Resolve that failed: its conversations and the board error code. */
  readonly error: { readonly rootEventIds: readonly string[]; readonly code: string } | null;
}

export interface BoardSnapshot {
  readonly view: BoardView;
  readonly online: boolean;
  /** The person paused sending from this board (Hold / Resume). */
  readonly held: boolean;
  readonly drafts: ReadonlyMap<string, SteerDraft>;
  readonly plan: PlanEditState;
  readonly lookups: ReadonlyMap<number, SeqLookup>;
  /** Unresolved conversations that need the person, stale ones included (marked `stale`). */
  readonly attention: readonly AttentionItem[];
  /** Unresolved conversations the person can still act on (the badge and the Needs-you count). */
  readonly attentionCount: number;
  /** What the strip shows: attention plus resolved items held until the board closes. */
  readonly shownAttention: readonly ShownAttention[];
  /** The host lets the person resolve items (host status boardResolve). */
  readonly canResolve: boolean;
  readonly resolve: ResolveState;
}

const EMPTY_DRAFT: SteerDraft = { text: "", clientRequestId: null, sending: false, error: null };
const IDLE_PLAN: PlanEditState = { draft: null, saving: false, conflict: false, error: null };
const IDLE_RESOLVE: ResolveState = { pending: new Set(), error: null };
/** Attention events re-read by seq per request after a reconnect (BOARD_READ_MAX_LIMIT). */
const RESOLUTION_RECHECK_BATCH = 200;
/** A passing failure of that re-read is tried again this many times, this far apart. */
const RESOLUTION_RECHECK_RETRIES = 2;
const RESOLUTION_RECHECK_RETRY_MS = 2000;
/** Refusals that will not pass on a retry (an owning machine without seq reads, or no route to it). */
const RESOLUTION_RECHECK_FINAL: ReadonlySet<string> = new Set(["remote_outdated", "not_available", "unsupported_peer", "invalid_input"]);
/** Retained watches end this long after their last subscriber, so the entry and the overview can swap without a resubscribe. */
export const BOARD_RELEASE_GRACE_MS = 1500;
/** Consecutive resyncs before the view stops and reports an error instead of looping. */
const MAX_RESYNCS = 3;

const seenStorageKey = (boardId: string) => "goat2.board.seen." + boardId;

function readSeen(boardId: string): number | null {
  try {
    const raw = globalThis.localStorage?.getItem(seenStorageKey(boardId));
    const value = raw === null || raw === undefined ? NaN : Number(raw);
    return Number.isFinite(value) ? value : null;
  } catch {
    return null;
  }
}

function writeSeen(boardId: string, seq: number): void {
  try {
    globalThis.localStorage?.setItem(seenStorageKey(boardId), String(seq));
  } catch {
    // Storage may be full or blocked (private mode): the divider then starts from the owner's read position.
  }
}

export interface BoardStoreOptions {
  readonly releaseGraceMs?: number;
  readonly seenKey?: string;
}

function withMembers(view: BoardView, result: BoardMembersResult): BoardView {
  const members = result.members.filter(member => member.active);
  const active = new Set(members.map(member => member.memberId));
  return {
    ...view,
    members,
    formerMembers: result.members.filter(member => !member.active && !active.has(member.memberId)),
    roster: result.roster?.filter(row => row.active) ?? [],
    channels: view.channelsRevision ? view.channels : result.channels ?? view.channels,
  };
}

export class BoardStore {
  private snapshot: BoardSnapshot;
  private readonly listeners = new Set<() => void>();
  private refs = 0;
  private live = false;
  private generation = 0;
  private resyncs = 0;
  /**
   * Highest seq this store has received without a gap: read pages (nextAfterSeq) and the subscription's own stream (the
   * host sends every event after the subscribe cursor, in order). A post's answer or the newest event shown never moves
   * it, so a resume after any number of disconnects or stops reads everything it has not seen.
   */
  private recoveredSeq = 0;
  private subscription: { readonly close: () => void } | null = null;
  private stopConnection: (() => void) | null = null;
  private releaseTimer: ReturnType<typeof setTimeout> | null = null;
  private v2 = false;
  private resolvable = false;
  private stopStatus: (() => void) | undefined;
  private memberRequest = 0;
  private refreshing: number | null = null;
  private wasOnline: boolean;
  private readonly attentionHolds = new Map<string, null>();
  readonly source: BoardSource;
  readonly boardId: string;
  private readonly options: BoardStoreOptions;

  constructor(source: BoardSource, boardId: string, options: BoardStoreOptions = {}) {
    this.source = source;
    this.boardId = boardId;
    this.options = options;
    this.wasOnline = connectionOpen(source);
    this.snapshot = {
      view: emptyBoardView(boardId), online: this.wasOnline, held: false, drafts: new Map(), plan: IDLE_PLAN, lookups: new Map(),
      attention: [], attentionCount: 0, shownAttention: [], canResolve: false, resolve: IDLE_RESOLVE,
    };
  }

  // ---- external store ---------------------------------------------------------------------------------------------

  readonly getSnapshot = (): BoardSnapshot => this.snapshot;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    this.retain();
    return () => {
      if (!this.listeners.delete(listener)) return;
      this.release();
    };
  };

  private emit(next: Partial<BoardSnapshot>): void {
    let snapshot: BoardSnapshot = { ...this.snapshot, ...next };
    if (next.view && next.view !== this.snapshot.view) snapshot = { ...snapshot, ...this.deriveAttention(next.view) };
    this.snapshot = snapshot;
    for (const listener of [...this.listeners]) listener();
  }

  private deriveAttention(view: BoardView): Pick<BoardSnapshot, "attention" | "attentionCount" | "shownAttention"> {
    const attention = attentionItems(view);
    const live = new Map(attention.map((item) => [item.rootEventId, item]));
    const shown: ShownAttention[] = attention.map((item) => ({ ...item, held: false }));
    // Anti-jitter: an item the person saw stays (marked held) until the board closes, as a read thread row stays in
    // Priority until Clear read (holdThreadPriorityRank).
    for (const previous of this.snapshot.shownAttention) {
      if (live.has(previous.rootEventId)) continue;
      const rank = holdThreadPriorityRank({ rank: null, key: previous.rootEventId, settledOverride: null, holds: this.attentionHolds });
      if (rank !== null) shown.push({ ...previous, held: true });
    }
    for (const item of attention) this.attentionHolds.set(item.rootEventId, null);
    return { attention, attentionCount: actionableAttention(attention).length, shownAttention: shown };
  }

  /** The board closed: held items go, and what was shown counts as seen for the next "new" divider. */
  releaseAttentionHolds(): void {
    this.attentionHolds.clear();
    const shownAttention = this.snapshot.shownAttention.filter((item) => !item.held);
    if (shownAttention.length !== this.snapshot.shownAttention.length) this.emit({ shownAttention });
  }

  // ---- lifecycle ----------------------------------------------------------------------------------------------------

  private retain(): void {
    this.refs += 1;
    if (this.releaseTimer !== null) {
      clearTimeout(this.releaseTimer);
      this.releaseTimer = null;
    }
    if (this.live) return;
    this.live = true;
    // The connection may have changed while nobody watched: start from what it is now.
    this.wasOnline = connectionOpen(this.source);
    if (this.snapshot.online !== this.wasOnline) this.emit({ online: this.wasOnline });
    this.stopStatus = this.source.watchHostStatus?.((status) => {
      const resolvable = status?.boardResolve === true;
      if (resolvable !== this.resolvable) {
        this.resolvable = resolvable;
        this.emit({ canResolve: resolvable });
      }
      const next = status?.boardWsV2 === true;
      if (next === this.v2) return;
      this.v2 = next;
      if (this.subscription && this.wasOnline && status) void this.start();
    });
    this.stopConnection = this.source.subscribeConnection?.(() => this.onConnection()) ?? null;
    void this.start();
  }

  private release(): void {
    this.refs = Math.max(0, this.refs - 1);
    if (this.refs > 0 || !this.live) return;
    const grace = this.options.releaseGraceMs ?? BOARD_RELEASE_GRACE_MS;
    if (grace <= 0) this.stop();
    else this.releaseTimer = setTimeout(() => { this.releaseTimer = null; if (this.refs === 0) this.stop(); }, grace);
  }

  private stop(): void {
    this.live = false;
    this.generation += 1;
    this.subscription?.close();
    this.subscription = null;
    this.stopStatus?.();
    this.stopConnection?.();
    this.stopConnection = null;
  }

  private onConnection(): void {
    const online = connectionOpen(this.source);
    if (online === this.wasOnline) return;
    this.wasOnline = online;
    this.emit({ online });
    // A reconnect: the host forgot this connection's watches, so subscribe again after the last seq shown.
    if (online && this.live) void this.start();
  }

  /** Subscribe (resuming after the last seq when the view holds events of a known epoch), then load or catch up. */
  private async start(): Promise<void> {
    const generation = ++this.generation;
    this.subscription?.close();
    const view = this.snapshot.view;
    const cursor = view.epoch !== null && view.status === "ready" ? { afterSeq: this.recoveredSeq, epoch: view.epoch } : undefined;
    const watch = this.source.subscribeBoard(this.boardId, (update) => this.onUpdate(generation, update), this.v2 ? { ...cursor, v2: true } : cursor);
    this.subscription = watch;
    const answer = await subscriptionOf(watch.answer);
    if (generation !== this.generation) return;
    if (!answer.ok) {
      if (RESYNC_CODES.has(answer.failure.code)) return this.resync();
      this.emit({ view: { ...this.snapshot.view, status: this.snapshot.view.status === "ready" ? "ready" : "error", error: answer.failure.code } });
      return;
    }
    const summary = answer.value.summary;
    if (!summary) {
      // Subscribing never creates a board; the watch goes live (a summary update) once the owner creates it.
      this.emit({ view: { ...emptyBoardView(this.boardId), status: "missing" } });
      return;
    }
    if (cursor && summary.epoch !== cursor.epoch) return this.resync();
    this.emit({ view: { ...this.snapshot.view, summary, epoch: summary.epoch, error: null } });
    if (cursor) await this.catchUp(generation, cursor.afterSeq);
    else await this.loadFirst(generation);
  }

  private listChannels() {
    return this.v2 ? runBoardAction(this.source, { action: "channel", input: { boardId: this.boardId, op: "list", includeArchived: true } }) : null;
  }

  private async loadFirst(generation: number): Promise<void> {
    const boardId = this.boardId;
    const request = ++this.memberRequest;
    const [read, members, plan, channels] = await Promise.all([
      runBoardAction(this.source, { action: "read", input: { boardId, limit: BOARD_FIRST_PAGE } }),
      runBoardAction(this.source, { action: "members", input: { boardId, includeInactive: true } }),
      runBoardAction(this.source, { action: "plan_read", input: { boardId } }),
      this.listChannels(),
    ]);
    if (generation !== this.generation) return;
    if (!read.ok) return this.failLoad(read.failure);
    this.recoveredSeq = Math.max(this.recoveredSeq, read.value.result.nextAfterSeq);
    let view = applyRead({ ...this.snapshot.view, epoch: this.snapshot.view.epoch ?? read.value.result.epoch }, read.value.result);
    if (read.value.result.epoch !== view.epoch) return this.resync();
    for (const response of [members, plan]) {
      if (!response.ok && ["not_available", "remote_outdated"].includes(response.failure.code)) return this.failLoad(response.failure);
    }
    if (members.ok && request === this.memberRequest) view = withMembers(view, members.value.result);
    if (channels?.ok && channels.value.result.channelsRevision >= view.channelsRevision) {
      const { channels: rows, channelsRevision } = channels.value.result;
      view = { ...view, channels: rows, channelsRevision };
    }
    if (plan.ok && (!view.plan || view.plan.revision <= plan.value.result.plan.revision)) view = { ...view, plan: plan.value.result.plan };
    this.resyncs = 0;
    this.emit({ view: { ...view, status: "ready", error: null } });
  }

  /**
   * After a reconnect: read every page after the resume cursor, then refresh members and plan. The cursor is this
   * loop's own (nextAfterSeq of each page): a post or live event answered meanwhile with a newer seq must not make it
   * skip pages not read yet.
   */
  private async catchUp(generation: number, from: number): Promise<void> {
    let afterSeq = from;
    for (;;) {
      const epoch = this.snapshot.view.epoch;
      if (epoch === null) return;
      const page = await runBoardAction(this.source, { action: "read", input: { boardId: this.boardId, afterSeq, epoch, limit: BOARD_CATCH_UP_PAGE } });
      if (generation !== this.generation) return;
      if (!page.ok) return this.failLoad(page.failure);
      this.recoveredSeq = Math.max(this.recoveredSeq, page.value.result.nextAfterSeq);
      this.emit({ view: applyRead(this.snapshot.view, page.value.result) });
      if (!page.value.result.more || page.value.result.nextAfterSeq <= afterSeq) break;
      afterSeq = page.value.result.nextAfterSeq;
    }
    const request = ++this.memberRequest;
    const [members, plan, channels] = await Promise.all([
      runBoardAction(this.source, { action: "members", input: { boardId: this.boardId, includeInactive: true } }),
      runBoardAction(this.source, { action: "plan_read", input: { boardId: this.boardId } }),
      this.listChannels(),
      this.recheckResolutions(generation),
    ]);
    if (generation !== this.generation) return;
    let view = this.snapshot.view;
    for (const response of [members, plan]) {
      if (!response.ok && ["not_available", "remote_outdated"].includes(response.failure.code)) return this.failLoad(response.failure);
    }
    if (members.ok && request === this.memberRequest) view = withMembers(view, members.value.result);
    if (channels?.ok && channels.value.result.channelsRevision >= view.channelsRevision) {
      const { channels: rows, channelsRevision } = channels.value.result;
      view = { ...view, channels: rows, channelsRevision };
    }
    if (plan.ok && (!view.plan || view.plan.revision <= plan.value.result.plan.revision)) view = { ...view, plan: plan.value.result.plan };
    this.resyncs = 0;
    this.emit({ view: { ...view, status: "ready", error: null } });
  }

  /**
   * After a reconnect: an item resolved while this view was away is an older event, so the catch-up pages miss it.
   * Reading every unresolved attention event again by seq, in batches, brings their resolved receipts back. A lost
   * place starts over; a passing failure is tried again shortly.
   */
  private async recheckResolutions(generation: number, attempt = 0): Promise<void> {
    const view = this.snapshot.view;
    if (!this.v2 || !this.resolvable || view.epoch === null) return;
    const ids = new Set(this.snapshot.attention.flatMap((item) => item.eventIds));
    const seqs = view.events.filter((event) => ids.has(event.eventId)).map((event) => event.seq);
    for (let at = 0; at < seqs.length; at += RESOLUTION_RECHECK_BATCH) {
      const batch = seqs.slice(at, at + RESOLUTION_RECHECK_BATCH);
      const read = await runBoardAction(this.source, { action: "read", input: { boardId: this.boardId, epoch: view.epoch, seqs: batch } });
      if (generation !== this.generation) return;
      if (!read.ok) {
        if (RESYNC_CODES.has(read.failure.code)) return this.resync();
        if (attempt < RESOLUTION_RECHECK_RETRIES && !RESOLUTION_RECHECK_FINAL.has(read.failure.code)) {
          setTimeout(() => { if (generation === this.generation) void this.recheckResolutions(generation, attempt + 1); }, RESOLUTION_RECHECK_RETRY_MS);
        }
        return;
      }
      if (read.value.result.epoch !== this.snapshot.view.epoch) return this.resync();
      this.emit({ view: applyRead(this.snapshot.view, read.value.result) });
    }
  }

  private failLoad(failure: BoardFailure): void {
    if (RESYNC_CODES.has(failure.code)) return this.resync();
    this.emit({ view: { ...this.snapshot.view, status: this.snapshot.view.status === "ready" ? "ready" : "error", error: failure.code } });
  }

  /** Start over: drop the cached events (their epoch or cursor is gone) and subscribe from the newest window. */
  private resync(): void {
    this.resyncs += 1;
    this.recoveredSeq = 0;
    this.subscription?.close();
    this.subscription = null;
    if (this.resyncs > MAX_RESYNCS) {
      this.generation += 1;
      this.emit({ view: { ...emptyBoardView(this.boardId), status: "error", error: "resync" } });
      return;
    }
    this.emit({ view: emptyBoardView(this.boardId), lookups: new Map() });
    if (this.live) void this.start();
  }

  /** Try a failed load again (the error state's retry button). */
  retry(): void {
    this.resyncs = 0;
    if (this.live) void this.start();
  }

  private async refreshMembers(generation: number): Promise<void> {
    const request = ++this.memberRequest;
    // A burst of updates needs at most one in-flight read and one trailing refresh.
    if (this.refreshing === generation) return;
    this.refreshing = generation;
    const answer = await runBoardAction(this.source, { action: "members", input: { boardId: this.boardId, includeInactive: true } });
    if (generation !== this.generation) return;
    this.refreshing = null;
    if (request !== this.memberRequest) return this.refreshMembers(generation);
    if (answer.ok) this.emit({ view: withMembers(this.snapshot.view, answer.value.result) });
    else this.failLoad(answer.failure);
  }

  private onUpdate(generation: number, update: BoardUpdate): void {
    if (generation !== this.generation) return;
    // The subscription's stream has no gaps after its cursor, so its events count as recovered.
    if (update.type === "event" && (this.snapshot.view.epoch === null || update.event.epoch === this.snapshot.view.epoch)) {
      this.recoveredSeq = Math.max(this.recoveredSeq, update.event.seq);
    }
    const wasMissing = this.snapshot.view.status === "missing";
    const outcome = applyUpdate(this.snapshot.view, update);
    if (outcome.resync) return this.resync();
    if (outcome.view !== this.snapshot.view) {
      this.emit({ view: outcome.view });
      if (this.v2 && (update.type === "channels" || update.type === "event" || update.type === "member")) void this.refreshMembers(generation);
    }
    // The board was created while watched: load its first window, members and plan.
    if (wasMissing && update.type === "summary") void this.loadFirst(generation);
  }

  // ---- reads --------------------------------------------------------------------------------------------------------

  /** The read position the "new" divider pins when the board opens: this device's last seen seq, else the owner's. */
  entrySeq(): number | null {
    const seen = readSeen(this.options.seenKey ?? this.boardId);
    if (seen !== null) return seen;
    const ownerId = this.snapshot.view.summary?.ownerThreadId;
    const owner = this.snapshot.view.members.find((member) => member.origin === "owner" || member.threadKey === ownerId);
    return owner ? owner.lastReadSeq : null;
  }

  /** Remember the newest seq shown as seen (when the board closes). */
  markSeen(): void {
    const seq = this.snapshot.view.lastSeq;
    if (seq > 0) writeSeen(this.options.seenKey ?? this.boardId, seq);
  }

  /** One event by seq for a #seq link: the cached one, else read exactly that seq (afterSeq: seq - 1, limit: 1). */
  async lookupSeq(seq: number): Promise<SeqLookup> {
    const cached = this.snapshot.view.events.find((event) => event.seq === seq);
    if (cached) return { state: "found", event: cached };
    const known = this.snapshot.lookups.get(seq);
    if (known && known.state !== "loading") return known;
    const view = this.snapshot.view;
    const summary = view.summary;
    if (!summary || summary.tombstoned || seq < summary.retainedFromSeq || seq > summary.highWater || seq <= 0 || view.epoch === null) {
      return this.setLookup(seq, { state: "unavailable" });
    }
    const generation = this.generation;
    this.setLookup(seq, { state: "loading" });
    const read = await runBoardAction(this.source, { action: "read", input: { boardId: this.boardId, epoch: view.epoch, ...(this.v2 ? { seqs: [seq] } : { afterSeq: seq - 1, limit: 1 }) } });
    if (generation !== this.generation || this.snapshot.view.epoch !== view.epoch) return { state: "unavailable" };
    // Only the exact seq counts: the next visible event (after a compacted or pre-join one) is not it.
    const event = read.ok ? read.value.result.events.find((candidate) => candidate.seq === seq && candidate.epoch === view.epoch && candidate.boardId === this.boardId) : undefined;
    // Keep its resolution (receipts only; the timeline and the resume cursor stay as they are), so revealing an older
    // resolved event never brings it back as needing the person.
    if (read.ok) {
      let receipts = this.snapshot.view.receipts;
      for (const receipt of read.value.result.resolvedReceipts ?? []) receipts = withReceipt(receipts, receipt);
      if (receipts !== this.snapshot.view.receipts) this.emit({ view: { ...this.snapshot.view, receipts } });
    }
    return this.setLookup(seq, event ? { state: "found", event } : { state: "unavailable" });
  }

  /** Only a click extends the visible window. A hover preview must never alter the timeline or resume cursor. */
  async revealSeq(seq: number): Promise<boolean> {
    const result = await this.lookupSeq(seq);
    const view = this.snapshot.view;
    if (result.state !== "found" || result.event.epoch !== view.epoch || view.summary?.tombstoned) return false;
    const events = mergeEvents(view.events, [result.event], view.epoch);
    if (events !== view.events) this.emit({ view: { ...view, events } });
    return true;
  }

  private setLookup(seq: number, lookup: SeqLookup): SeqLookup {
    const lookups = new Map(this.snapshot.lookups).set(seq, lookup);
    this.emit({ lookups });
    return lookup;
  }

  // ---- Quick steer --------------------------------------------------------------------------------------------------

  draftFor(memberId: string): SteerDraft {
    return this.snapshot.drafts.get(memberId) ?? EMPTY_DRAFT;
  }

  setDraft(memberId: string, text: string): void {
    const before = this.draftFor(memberId);
    if (before.text === text) return;
    // Different text is a different payload: it needs its own request id (the old one would be an idempotency_conflict).
    const drafts = new Map(this.snapshot.drafts).set(memberId, { ...before, text, clientRequestId: null, error: null });
    this.emit({ drafts });
  }

  setHeld(held: boolean): void {
    if (this.snapshot.held !== held) this.emit({ held });
  }

  /** Why sending to a member is locked right now, or null when it may send. */
  sendLock(member: BoardMembership | undefined): "held" | "offline" | "readOnly" | "inactive" | null {
    const { held, online, view } = this.snapshot;
    if (held) return "held";
    if (!online) return "offline";
    if (!view.summary || view.summary.readOnly || view.summary.tombstoned) return "readOnly";
    if (!member || !member.active || !view.members.some((candidate) => candidate.memberId === member.memberId)) return "inactive";
    return null;
  }

  /**
   * Post the draft to one member (to: [memberId], never a broadcast). The request id is made once per text and reused
   * by every retry; a failure keeps the draft and its id, and nothing is sent again by itself.
   */
  async sendSteer(member: BoardMembership): Promise<boolean> {
    const draft = this.draftFor(member.memberId);
    const text = draft.text.trim();
    if (text === "" || draft.sending || this.sendLock(member) !== null) return false;
    const clientRequestId = draft.clientRequestId ?? newClientRequestId();
    this.putDraft(member.memberId, { ...draft, clientRequestId, sending: true, error: null });
    const answer = await runBoardAction(this.source, {
      action: "post",
      input: { boardId: this.boardId, kind: "instruction", text, to: [member.memberId], broadcast: false, clientRequestId },
    });
    const current = this.draftFor(member.memberId);
    if (!answer.ok) {
      this.putDraft(member.memberId, { ...current, sending: false, error: answer.failure.code });
      return false;
    }
    const event = answer.value.result.event;
    const view = this.snapshot.view;
    const events = mergeEvents(view.events, [event], view.epoch ?? event.epoch);
    // The person may have typed more while it was sending: keep that text as a new draft.
    const rest: SteerDraft = current.text === draft.text ? EMPTY_DRAFT : { ...current, clientRequestId: null, sending: false, error: null };
    this.emit({
      view: events === view.events ? view : { ...view, events, lastSeq: Math.max(view.lastSeq, event.seq) },
      drafts: new Map(this.snapshot.drafts).set(member.memberId, rest),
    });
    return true;
  }

  private putDraft(memberId: string, draft: SteerDraft): void {
    this.emit({ drafts: new Map(this.snapshot.drafts).set(memberId, draft) });
  }

  // ---- Resolve ------------------------------------------------------------------------------------------------------

  /** Why the person cannot resolve items right now, or null when they can. */
  resolveLock(): "unsupported" | "offline" | "readOnly" | null {
    const { online, view, canResolve } = this.snapshot;
    if (!canResolve) return "unsupported";
    if (!online) return "offline";
    if (!view.summary || view.summary.readOnly || view.summary.tombstoned) return "readOnly";
    return null;
  }

  /**
   * Resolve conversations for the person: `ack` with `resolved` for each event, one at a time (a connection runs at
   * most four board actions). "stale" settles only the stale events (Clear all), "all" every unresolved one. Each
   * answered receipt applies at once; a failure stops there, keeps the rest and reports the board error code.
   */
  async resolveItems(items: readonly AttentionItem[], which: "all" | "stale"): Promise<boolean> {
    const busy = this.snapshot.resolve.pending;
    const targets = items.filter((item) => !busy.has(item.rootEventId));
    if (targets.length === 0 || this.resolveLock() !== null) return false;
    const roots = new Set(targets.map((item) => item.rootEventId));
    this.emit({ resolve: { pending: new Set([...busy, ...roots]), error: null } });
    let failure: string | null = null;
    for (const eventId of targets.flatMap((item) => (which === "stale" ? item.staleEventIds : item.eventIds))) {
      const answer = await runBoardAction(this.source, { action: "ack", input: { boardId: this.boardId, eventId, state: "resolved" } });
      if (!answer.ok) {
        failure = answer.failure.code;
        break;
      }
      const receipts = withReceipt(this.snapshot.view.receipts, answer.value.result.receipt);
      if (receipts !== this.snapshot.view.receipts) this.emit({ view: { ...this.snapshot.view, receipts } });
    }
    // What the person resolved leaves now; holds are for items that resolved on their own while watched.
    for (const root of roots) this.attentionHolds.delete(root);
    const pending = new Set([...this.snapshot.resolve.pending].filter((root) => !roots.has(root)));
    this.emit({
      shownAttention: this.snapshot.shownAttention.filter((item) => !(item.held && roots.has(item.rootEventId))),
      resolve: { pending, error: failure === null ? null : { rootEventIds: [...roots], code: failure } },
    });
    return failure === null;
  }

  // ---- Plan ---------------------------------------------------------------------------------------------------------

  beginPlanEdit(): void {
    if (this.snapshot.plan.draft) return;
    const plan = this.snapshot.view.plan;
    this.emit({
      plan: { draft: { baseRevision: plan?.revision ?? 0, goal: plan?.goal ?? { title: "", line: "" }, outcomes: plan?.outcomes ?? [] }, saving: false, conflict: false, error: null },
    });
  }

  updatePlanDraft(change: (draft: PlanDraft) => PlanDraft): void {
    const draft = this.snapshot.plan.draft;
    if (draft) this.emit({ plan: { ...this.snapshot.plan, draft: change(draft) } });
  }

  cancelPlanEdit(): void {
    if (!this.snapshot.plan.saving) this.emit({ plan: IDLE_PLAN });
  }

  /** Replacing a competing plan requires explicit review of that exact revision. */
  async savePlan(reviewedRevision?: number): Promise<boolean> {
    const state = this.snapshot.plan;
    const draft = state.draft;
    const view = this.snapshot.view;
    if (!draft || state.saving || view.summary?.readOnly || view.summary?.tombstoned) return false;
    const expectedRevision = state.conflict ? reviewedRevision : draft.baseRevision;
    if (expectedRevision === undefined || (state.conflict && expectedRevision !== view.plan?.revision)) return false;
    this.emit({ plan: { ...state, saving: true, error: null } });
    const goal = draft.goal.title.trim() === "" && draft.goal.line.trim() === "" ? undefined : { title: draft.goal.title.trim(), line: draft.goal.line.trim() };
    const outcomes = draft.outcomes.map((outcome) => ({ ...view.plan?.outcomes.find(item => item.id === outcome.id), ...outcome, text: outcome.text.trim() })).filter((outcome) => outcome.text !== "");
    const answer = await runBoardAction(this.source, {
      action: "plan_update",
      input: { boardId: this.boardId, expectedRevision, outcomes, ...(goal ? { goal } : {}) },
    });
    if (answer.ok) {
      const plan = answer.value.result.plan;
      // Edits typed while the save was in flight were not in it: keep them, now against the saved revision.
      const latest = this.snapshot.plan.draft;
      const edited = latest !== null && latest !== draft;
      this.emit({
        view: applyUpdate(this.snapshot.view, { type: "plan", plan }).view,
        plan: edited ? { draft: { ...latest, baseRevision: plan.revision }, saving: false, conflict: false, error: null } : IDLE_PLAN,
      });
      return true;
    }
    if (answer.failure.code === "plan_conflict") {
      const fresh = await runBoardAction(this.source, { action: "plan_read", input: { boardId: this.boardId } });
      if (!fresh.ok) {
        // A revision number alone cannot tell the person what they would overwrite.
        this.emit({ plan: { ...this.snapshot.plan, saving: false, error: fresh.failure.code } });
        return false;
      }
      const refreshed = applyUpdate(this.snapshot.view, { type: "plan", plan: fresh.value.result.plan }).view;
      const latest = this.snapshot.plan.draft ?? draft;
      this.emit({
        view: refreshed,
        plan: { draft: { ...latest, baseRevision: refreshed.plan?.revision ?? fresh.value.result.plan.revision }, saving: false, conflict: true, error: null },
      });
      return false;
    }
    this.emit({ plan: { ...this.snapshot.plan, saving: false, error: answer.failure.code } });
    return false;
  }
}

/** Board stores by host client (a new account or environment gets a new client) and board scope. */
const stores = new WeakMap<object, Map<string, BoardStore>>();

/**
 * The shared store of one board scope. The scope is the client (account generation), the environment and machine the
 * board lives on and the board id; an epoch change inside it starts the view over (resync).
 */
export function boardStoreFor(source: BoardSource, scope: { readonly environmentId?: string | null; readonly machine?: MachineRef | null; readonly boardId: string }, options?: BoardStoreOptions): BoardStore {
  let byScope = stores.get(source);
  if (!byScope) {
    byScope = new Map();
    stores.set(source, byScope);
  }
  const key = JSON.stringify([scope.environmentId, scope.machine?.nodeId, scope.boardId]);
  let store = byScope.get(key);
  if (!store) {
    store = new BoardStore(boardSourceFor(source, scope.machine), scope.boardId, scope.machine ? { ...options, seenKey: key } : options);
    byScope.set(key, store);
  }
  return store;
}

