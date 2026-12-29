// HostClient layer 1: the published snapshot, card publishing and card watchers, change notification, the local cache write
// and the raw frame send. The card draft, the card watcher clock and the cache payload live in @goat2/client snapshotCache.ts.
import { publishCardRevision } from "../cardSync.ts";
import type { ChunkedCowWrite, TextAppendHostFrame } from "../chunkedCow.ts";
import { clearEndedThreadTransient, type HostState, type ThreadView } from "../hostStore.ts";
import type { ClientFrame, ThreadCard } from "@goat2/contracts-rs";
import type { HostTimer } from "./platform.ts";
import { addCardWatcher, buildSnapshotCachePayload, markCardWatchers, shouldWakeAllCardWatchers, stageCardWrite, type CardWatchClock, type CardWatchPorts } from "../snapshotCache.ts";
import { CACHE_LINES, type CardChanges, CARD_WATCH_INTERVAL_MS, CARD_PUBLISH_MS, CARD_PUBLISH_HIDDEN_MS, type HostSnapshot, TOOL_OUTPUT_BATCH_MS } from "../clientSharedTypes.ts";
import { CACHE_CARDS_MAX, CACHE_THREADS_MAX } from "../snapshotCache.ts";
import { HostClientState } from "./state.ts";

type Timer = HostTimer;

/** Runs a listener Set safely without allocating a copy array in the common single-listener case. */
function invokeListeners(cbs: Set<() => void>): void {
  if (cbs.size === 1) {
    // Extract before invoking so unsubscribe+resubscribe or adding a sibling during callback never loops or double-fires.
    const cb = cbs.values().next().value;
    if (cb !== undefined) cb();
    return;
  }
  for (const cb of [...cbs]) {
    if (cbs.has(cb)) cb();
  }
}

export abstract class HostClientSnapshot extends HostClientState {
  protected readonly transientPageCards = new Set<string>();
  /** The card watchers and their shared clock (cardWakeAt) as @goat2/client's card watch helpers read them. */
  private readonly cardClock: CardWatchClock<Timer> = ((client: HostClientSnapshot) => ({
    get watchers() { return client.cardWatchers; },
    get wakeAt() { return client.cardWakeAt; },
    set wakeAt(at: number) { client.cardWakeAt = at; },
  }))(this);
  /** The platform's clock, timers and microtasks, looked up on every call (tests swap in fake timers). */
  private readonly clock: CardWatchPorts<Timer> = {
    now: () => Date.now(),
    setTimeout: (run, ms) => this.platform.timers.setTimeout(run, ms),
    clearTimeout: (timer) => this.platform.timers.clearTimeout(timer),
    queueMicrotask: (run) => this.platform.queueMicrotask(run),
  };

  protected clearThreadTransientNow(id: string, ended: ThreadCard) {
    this.flushStreamDrafts();
    const next = clearEndedThreadTransient(this.snapshot.state, id, ended);
    if (next !== this.snapshot.state) this.setState(next);
  }
  /**
   * Silently materializes buffered streaming / tool-output text_append deltas into one immutable CoW snapshot.
   * Never calls notify() and never cancels toolOutputTimer (P1-1: getSnapshot() must stay side-effect free for wakes).
   */
  protected flushStreamDrafts(): boolean {
    if (!this.streamDraft.hasPending()) return false;
    const prevThreads = this.snapshot.state.threads;
    const flushed = this.streamDraft.flush(this.snapshot.state);
    if (flushed.state === this.snapshot.state) return false;
    if (this.threadChunksSyncedRef === prevThreads && flushed.changedThreads.size > 0) {
      const writes: ChunkedCowWrite<ThreadView>[] = [];
      for (const id of flushed.changedThreads) {
        writes.push({ key: id, value: flushed.state.threads[id] });
      }
      this.threadChunks = this.threadChunks.applyBatch(writes);
      this.threadChunksSyncedRef = flushed.state.threads;
    }
    this.snapshot = { ...this.snapshot, state: flushed.state };
    return true;
  }
  /** Discards buffered streaming deltas for one thread (or all threads + cancels toolOutputTimer when omitted). */
  protected discardStreamDrafts(threadId?: string): void {
    if (threadId !== undefined) {
      this.streamDraft.discardThread(threadId);
      return;
    }
    this.streamDraft.clear();
    if (this.toolOutputTimer !== null) {
      this.platform.timers.clearTimeout(this.toolOutputTimer);
      this.toolOutputTimer = null;
    }
  }
  /** Buffers a high-frequency text_append delta in the Chunked CoW draft and schedules the matching cadence. */
  protected stageTextAppend(frame: TextAppendHostFrame): void {
    const step = this.streamDraft.stage(this.snapshot.state, frame);
    if (step === "noop") return;
    if (step === "resync") {
      this.send({ type: "resync_item", subId: frame.subId, itemId: frame.itemId });
      return;
    }
    if (step === "tool_output") {
      this.scheduleToolOutput();
      return;
    }
    if (this.listeners.size === 0 && !this.threadListeners.has(frame.threadId)) return;
    if (!this.platform.hasAnimationFrames()) {
      this.flushStreamDrafts();
      this.notify();
      return;
    }
    if (this.notifyScheduled) return;
    this.notifyScheduled = true;
    if (this.platform.documentHidden()) {
      this.platform.queueMicrotask(() => this.notifyNow());
    } else {
      this.platform.requestAnimationFrame(() => this.notifyNow());
    }
  }
  private syncThreadChunks(
    before: Readonly<Record<string, ThreadView>>,
    after: Readonly<Record<string, ThreadView>>,
  ): void {
    const synced = this.threadChunksSyncedRef ?? before;
    if (synced === after) return;
    const writes: ChunkedCowWrite<ThreadView>[] = [];
    for (const id in after) {
      if (after[id] !== synced[id]) writes.push({ key: id, value: after[id] });
    }
    for (const id in synced) {
      if (!(id in after)) writes.push({ key: id, value: undefined });
    }
    if (writes.length > 0) this.threadChunks = this.threadChunks.applyBatch(writes);
    this.threadChunksSyncedRef = after;
  }
  protected writeCard(id: string, card: ThreadCard | null) {
    // Always copy on the first write of a new cardDraft batch: getSnapshot() no longer flushes cardDraft, so mutating
    // snapshot.state.cards in place before rAF would silently corrupt cardRevisions and incremental card indexes.
    const write = stageCardWrite(this.cardDraft, this.snapshot.state.cards, true, id, card);
    if (!write) return;
    this.cardDraft = write.draft;
    // The thread ended and then immediately became active again inside the same card batch:
    // clear the ended run's stale transient state now before any new run frames arrive.
    if (write.reopened) this.clearThreadTransientNow(id, write.reopened);
    // Card watchers wake from the host frames themselves (see watchCards: no animation frame while hidden); watchCards
    // flushes any pending cardDraft right before invoking its callback. The publish below then does not wake them again.
    markCardWatchers(this.cardClock, id, this.clock);
    if (this.cardPublishTimer !== null) return;
    const hidden = this.platform.documentHidden();
    this.cardPublishTimer = this.platform.timers.setTimeout(() => this.publishCards(), hidden ? CARD_PUBLISH_HIDDEN_MS : CARD_PUBLISH_MS);
  }
  protected publishCards() {
    if (this.cardPublishTimer !== null) { this.platform.timers.clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null) {
      this.platform.cancelAnimationFrame(this.cardPublishFrame);
      this.cardPublishFrame = null;
    }
    const d = this.cardDraft;
    if (!d) return;
    this.cardDraft = null;
    if (d.clearEnded.size > 0) this.flushStreamDrafts();
    const s = this.snapshot.state;
    publishCardRevision(s.cards, d.cards, d.orderChanged ? null : d.ids);
    this.cardChangeIds = d.ids;
    // The new map has not left the client yet (set it before setState: a listener may read it at once).
    this.cardsShared = false;
    this.cardsPublishVersion += 1;
    try {
      let next: HostState = { ...s, cards: d.cards };
      for (const [id, ended] of d.clearEnded) {
        next = clearEndedThreadTransient(next, id, ended);
      }
      this.setState(next);
    } finally {
      this.cardChangeIds = undefined;
    }
  }

  getSnapshot = () => {
    this.flushStreamDrafts();
    this.cardsShared = true;
    return this.snapshot;
  };
  subscribe = (cb: () => void) => { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; };
  /** Subscribes only to changes affecting one thread's ThreadView (plus connection/cache/refusal changes). */
  subscribeThread = (threadId: string, cb: () => void) => {
    let set = this.threadListeners.get(threadId);
    if (!set) {
      set = new Set();
      this.threadListeners.set(threadId, set);
    }
    set.add(cb);
    return () => {
      const current = this.threadListeners.get(threadId);
      if (!current) return;
      current.delete(cb);
      if (current.size === 0) this.threadListeners.delete(threadId);
    };
  };
  /** Subscribes only to changes affecting one thread's live toolOutput (plus connection/cache/refusal changes). */
  subscribeToolOutput = (threadId: string, cb: () => void) => {
    let set = this.toolOutputListeners.get(threadId);
    if (!set) {
      set = new Set();
      this.toolOutputListeners.set(threadId, set);
    }
    set.add(cb);
    return () => {
      const current = this.toolOutputListeners.get(threadId);
      if (!current) return;
      current.delete(cb);
      if (current.size === 0) this.toolOutputListeners.delete(threadId);
    };
  };
  /** Subscribes only to changes affecting cards, bots, botWork, proactiveStatus, or card feed/connection state. */
  subscribeCards = (cb: () => void) => {
    this.cardsListeners.add(cb);
    return () => {
      this.cardsListeners.delete(cb);
    };
  };
  subscribeConnection = (cb: () => void) => { this.connectionListeners.add(cb); return () => { this.connectionListeners.delete(cb); }; };
  /** Watches the cards, woken from the host frames themselves (a microtask), never from an animation frame: Chromium
   * runs no animation frames for a hidden or covered window, and the readers that must act while the app is in the
   * background (P5-N notifications and the dock badge, S19) would otherwise hear nothing until the person comes back.
   * Wakes are coalesced: the first change after a quiet spell wakes the watcher at once, later ones at most once per
   * intervalMs (one timer), each with what changed since the last wake, so a reader can look at those cards only. Thread
   * lines (a streamed answer) never wake it unless the host also changed the thread's card. */
  watchCards = (cb: (changes: CardChanges) => void, opts: { intervalMs?: number } = {}) =>
    addCardWatcher(
      this.cardClock,
      (changes) => {
        if (this.cardDraft) this.publishCards();
        cb(changes);
      },
      opts.intervalMs ?? CARD_WATCH_INTERVAL_MS,
      this.clock,
    );

  private hasInterestedListeners(before: HostSnapshot, after: HostSnapshot): boolean {
    if (this.listeners.size > 0) return true;
    if (this.threadListeners.size === 0 && this.toolOutputListeners.size === 0 && this.cardsListeners.size === 0) {
      return false;
    }
    const globalChanged =
      before.connection !== after.connection ||
      before.everConnected !== after.everConnected ||
      before.disconnectCount !== after.disconnectCount ||
      before.intentionallyClosed !== after.intentionallyClosed ||
      before.fromCache !== after.fromCache ||
      before.accessRefused !== after.accessRefused;
    if (globalChanged) return true;
    if (this.threadListeners.size > 0 && before.state.threads !== after.state.threads) return true;
    if (this.toolOutputListeners.size > 0 && before.state.toolOutput !== after.state.toolOutput) return true;
    if (
      this.cardsListeners.size > 0 &&
      (before.computerUseState !== after.computerUseState ||
        this.lastNotifiedCardsPublishVersion !== this.cardsPublishVersion ||
        before.state.cards !== after.state.cards ||
        before.state.bots !== after.state.bots ||
        before.state.cardsCaughtUp !== after.state.cardsCaughtUp ||
        before.state.cardsSubId !== after.state.cardsSubId ||
        before.state.cardsResets !== after.state.cardsResets ||
        before.state.machinesReplaying !== after.state.machinesReplaying ||
        before.state.botWork !== after.state.botWork ||
        before.state.proactiveStatus !== after.state.proactiveStatus)
    ) {
      return true;
    }
    return false;
  }

  private advanceNotifiedBaseline(before: HostSnapshot, after: HostSnapshot): void {
    this.lastNotifiedSnapshot = after;
    this.lastNotifiedCardsPublishVersion = this.cardsPublishVersion;
    this.syncThreadChunks(before.state.threads, after.state.threads);
    this.lastNotifiedThreadChunks = this.threadChunks;
  }

  protected set(patch: Partial<HostSnapshot>) {
    const before = this.snapshot;
    let changed = false;
    for (const key of Object.keys(patch) as Array<keyof HostSnapshot>) {
      if (!Object.is(before[key], patch[key])) {
        changed = true;
        break;
      }
    }
    if (!changed) return;
    this.snapshot = { ...this.snapshot, ...patch };
    if (this.cardWatchers.size > 0 && shouldWakeAllCardWatchers(before, this.snapshot, this.cardChangeIds !== undefined)) {
      markCardWatchers(this.cardClock, null, this.clock);
    }
    const baseline = this.lastNotifiedSnapshot ?? before;
    if (!this.hasInterestedListeners(baseline, this.snapshot)) {
      // Keep diff baselines current so future subscribers never see stale pre-subscription diffs,
      // while avoiding any rAF / CVDisplayLink wakeup when nobody cares about this change.
      if (!this.notifyScheduled) this.advanceNotifiedBaseline(baseline, this.snapshot);
      return;
    }
    // At most one wake-up per animation frame (perf budget: a streamed answer sends many deltas per frame).
    // getSnapshot always returns the latest state; only the listeners wait. Without animation frames (tests), listeners
    // run at once. When hidden, coalesce via microtask so we never poke rAF / CVDisplayLink in a hidden window.
    if (!this.platform.hasAnimationFrames()) { this.notify(); return; }
    if (this.notifyScheduled) return;
    this.notifyScheduled = true;
    if (this.platform.documentHidden()) {
      this.platform.queueMicrotask(() => this.notifyNow());
    } else {
      this.platform.requestAnimationFrame(() => this.notifyNow());
    }
  }
  /** Run a scheduled notify now (an animation frame that just published cards); the scheduled one then does nothing. */
  private notifyNow() {
    if (!this.notifyScheduled) return;
    this.notifyScheduled = false;
    this.notify();
  }
  private notify() {
    this.notifyScheduled = false;
    this.flushStreamDrafts();
    const perf = this.platform.perfHook();
    const t0 = perf ? this.platform.monotonicNow() : 0;
    // Listeners now see every tool-output delta received so far: a pending batch has nothing left to deliver.
    if (this.toolOutputTimer !== null) { this.platform.timers.clearTimeout(this.toolOutputTimer); this.toolOutputTimer = null; }
    const before = this.lastNotifiedSnapshot ?? this.snapshot;
    const after = this.snapshot;
    const prevCardsPublishVersion = this.lastNotifiedCardsPublishVersion;
    const prevThreadChunks = this.lastNotifiedThreadChunks;
    this.lastNotifiedSnapshot = after;
    this.lastNotifiedCardsPublishVersion = this.cardsPublishVersion;
    this.syncThreadChunks(before.state.threads, after.state.threads);
    const changedThreadChunks = this.threadChunks.changedChunksSince(prevThreadChunks);
    this.lastNotifiedThreadChunks = this.threadChunks;
    for (const cb of this.listeners) cb();

    const globalChanged =
      before.connection !== after.connection ||
      before.everConnected !== after.everConnected ||
      before.disconnectCount !== after.disconnectCount ||
      before.intentionallyClosed !== after.intentionallyClosed ||
      before.fromCache !== after.fromCache ||
      before.accessRefused !== after.accessRefused;

    if (this.threadListeners.size > 0 && (globalChanged || changedThreadChunks.length > 0)) {
      if (this.threadListeners.size === 1) {
        const only = this.threadListeners.entries().next().value;
        if (only !== undefined) {
          const [threadId, cbs] = only;
          if (globalChanged || before.state.threads[threadId] !== after.state.threads[threadId]) {
            invokeListeners(cbs);
          }
        }
      } else {
        for (const [threadId, cbs] of [...this.threadListeners]) {
          if (globalChanged || before.state.threads[threadId] !== after.state.threads[threadId]) {
            invokeListeners(cbs);
          }
        }
      }
    }

    if (this.toolOutputListeners.size > 0 && (globalChanged || before.state.toolOutput !== after.state.toolOutput)) {
      if (this.toolOutputListeners.size === 1) {
        const only = this.toolOutputListeners.entries().next().value;
        if (only !== undefined) {
          const [threadId, cbs] = only;
          if (globalChanged || before.state.toolOutput[threadId] !== after.state.toolOutput[threadId]) {
            invokeListeners(cbs);
          }
        }
      } else {
        for (const [threadId, cbs] of [...this.toolOutputListeners]) {
          if (globalChanged || before.state.toolOutput[threadId] !== after.state.toolOutput[threadId]) {
            invokeListeners(cbs);
          }
        }
      }
    }

    if (
      this.cardsListeners.size > 0 &&
      (globalChanged ||
        before.computerUseState !== after.computerUseState ||
        prevCardsPublishVersion !== this.cardsPublishVersion ||
        before.state.cards !== after.state.cards ||
        before.state.bots !== after.state.bots ||
        before.state.cardsCaughtUp !== after.state.cardsCaughtUp ||
        before.state.cardsSubId !== after.state.cardsSubId ||
        before.state.cardsResets !== after.state.cardsResets ||
        before.state.machinesReplaying !== after.state.machinesReplaying ||
        before.state.botWork !== after.state.botWork ||
        before.state.proactiveStatus !== after.state.proactiveStatus)
    ) {
      invokeListeners(this.cardsListeners);
    }

    // mesh-30: how long the listeners (React's store reads and the renders they trigger) took.
    if (perf) perf("notify", { ms: this.platform.monotonicNow() - t0, listeners: this.listeners.size });
  }
  /**
   * A tool-output delta (HostState.toolOutput): listeners wake at most once per TOOL_OUTPUT_BATCH_MS (PRD part3
   * toolcalls.md 6.6: tool output refreshes at most 10 times a second), or sooner with any other change.
   */
  protected setToolOutput(state: HostState) {
    this.snapshot = { ...this.snapshot, state };
    this.scheduleToolOutput();
  }
  private scheduleToolOutput() {
    if (this.notifyScheduled || this.toolOutputTimer !== null) return;
    this.toolOutputTimer = this.platform.timers.setTimeout(() => {
      this.toolOutputTimer = null;
      if (this.listeners.size === 0 && this.toolOutputListeners.size === 0) {
        this.notify();
        return;
      }
      if (!this.platform.hasAnimationFrames() || this.platform.documentHidden()) { this.notify(); return; }
      // The batch joins the next frame, so output and text that arrive around it wake the listeners once in that frame.
      // A window that hides before the frame runs has no frames: then the same timer, armed once more, tells them.
      this.toolOutputTimer = this.platform.timers.setTimeout(() => { this.toolOutputTimer = null; this.notify(); }, TOOL_OUTPUT_BATCH_MS);
      if (this.notifyScheduled) return;
      this.notifyScheduled = true;
      this.platform.requestAnimationFrame(() => this.notifyNow());
    }, TOOL_OUTPUT_BATCH_MS);
  }
  protected setState(state: HostState) { this.set({ state }); }

  protected override send(frame: ClientFrame) { this.transport.send(frame); }

  /** Ends the wait for the machines the held cursor covers: one that sent cards, or that left and has no entry. The entry of
   * a machine that sent nothing since its reset is 0, also in the catch-up of another machine or of this host. */
  protected releaseCaughtUpMachines() {
    const remotes = this.snapshot.state.cardCursor?.remotes;
    for (const nodeId of this.machinesDropped.keys()) {
      if (remotes?.find((remote) => remote.nodeId === nodeId)?.cardSeq !== 0) this.machinesDropped.delete(nodeId);
    }
  }

  /** Whether cards a reset dropped are still on their way, so the held ones are only a part. */
  private cardsIncomplete(): boolean {
    const now = Date.now();
    for (const [nodeId, until] of this.machinesDropped) if (until <= now) this.machinesDropped.delete(nodeId);
    return this.cardsDropped || this.machinesDropped.size > 0;
  }

  /** The local cache write. Nothing is kept while the host refuses this device (P1-01.5, GOAT 1 #3472: v1's
   * refuseConnection, keptPerComputerStore.ts:170-178, purges what was kept and starts the reads over). Waiting, pinned
   * and bot cards first, then running ones, then the newest (@goat2/client cardCache.ts). */
  protected saveCache() {
    if (!this.cache || this.snapshot.accessRefused || this.cardsIncomplete()) return;
    this.cache.save(this.cachePayload());
  }

  /**
   * saveCache for a steady card feed, which catches up after every push: the cache builds the payload when it writes. A
   * payload built between a reset and its catch-up would replace a whole copy with a partial one, so there is none then.
   */
  protected saveCacheLazily() {
    if (!this.cache || this.snapshot.accessRefused) return;
    if (!this.cache.saveLazily) { this.saveCache(); return; }
    this.cache.saveLazily(() => {
      const { state, accessRefused } = this.snapshot;
      const replaying = Object.values(state.threads).some((view) => view.subId !== null && !view.subscriptionError && !view.caughtUp && view.lines.length === 0);
      return accessRefused || this.cardsIncomplete() || replaying ? null : this.cachePayload();
    });
  }

  private cachePayload() {
    if (this.cardDraft) this.publishCards();
    this.flushStreamDrafts();
    const limits = { cards: CACHE_CARDS_MAX, threads: CACHE_THREADS_MAX, lines: CACHE_LINES };
    const { payload, sharesCards } = buildSnapshotCachePayload(this.snapshot.state, limits);
    // The published map itself goes to the cache: a later card must copy it first.
    if (sharesCards) this.cardsShared = true;
    if (this.transientPageCards.size) {
      payload.cards = Object.fromEntries(Object.entries(payload.cards).filter(([id]) => !this.transientPageCards.has(id)));
    }
    return payload;
  }
}
