// HostClient layer 1: the published snapshot, card publishing and card watchers, change notification, the local cache write and the raw frame send.
import { publishCardRevision } from "../cardRevisions.ts";
import { threadKey } from "../threadIdentity.ts";
import { goat2PerfHook } from "../perfHook.ts";
import { clearEndedThreadTransient, isEndedCardStatus, type HostState } from "../store.ts";
import type { ClientFrame, LogLine, ThreadCard } from "../wire.ts";
import { CACHE_LINES, type CardChanges, CARD_WATCH_INTERVAL_MS, CARD_PUBLISH_MS, CARD_PUBLISH_HIDDEN_MS, type CardWatcher, type HostSnapshot, TOOL_OUTPUT_BATCH_MS } from "./shared.ts";
import { CACHE_CARDS_MAX, CACHE_THREADS_MAX } from "./cache.ts";
import { HostClientState } from "./state.ts";

export abstract class HostClientSnapshot extends HostClientState {
  protected clearThreadTransientNow(id: string, ended: ThreadCard) {
    const next = clearEndedThreadTransient(this.snapshot.state, id, ended);
    if (next !== this.snapshot.state) this.setState(next);
  }
  protected writeCard(id: string, card: ThreadCard | null) {
    const prev = (this.cardDraft?.cards ?? this.snapshot.state.cards)[id];
    if (card === null && prev === undefined) return;
    if (card !== null && prev === card) return;
    const d = (this.cardDraft ??= {
      cards: this.cardsShared ? { ...this.snapshot.state.cards } : this.snapshot.state.cards,
      ids: new Set(),
      clearEnded: new Map(),
      orderChanged: false,
    });
    if (prev === undefined || card === null) d.orderChanged = true;
    if (card) d.cards[id] = card;
    else delete d.cards[id];
    d.ids.add(id);
    if (card && isEndedCardStatus(card.status)) {
      if (!prev || !isEndedCardStatus(prev.status)) d.clearEnded.set(id, card);
    } else {
      const ended = d.clearEnded.get(id);
      if (ended !== undefined) {
        d.clearEnded.delete(id);
        // The thread ended and then immediately became active again inside the same card batch:
        // clear the ended run's stale transient state now before any new run frames arrive.
        this.clearThreadTransientNow(id, ended);
      }
    }
    // Card watchers wake from the host frames themselves (see watchCards: no animation frame while hidden); they read
    // through getSnapshot, which publishes the draft first. The publish below then does not wake them again.
    for (const w of this.cardWatchers) {
      if (!w.all) w.ids.add(id);
      this.wakeCardWatcher(w);
    }
    if (this.cardPublishTimer !== null) return;
    const hidden = typeof document !== "undefined" && document.visibilityState === "hidden";
    this.cardPublishTimer = setTimeout(() => this.publishCards(), hidden ? CARD_PUBLISH_HIDDEN_MS : CARD_PUBLISH_MS);
    // In an animation frame the listeners hear the cards in that same frame (not one frame later).
    if (typeof requestAnimationFrame === "function") this.cardPublishFrame = requestAnimationFrame(() => { this.publishCards(); this.notifyNow(); });
  }
  protected publishCards() {
    if (this.cardPublishTimer !== null) { clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null) {
      if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.cardPublishFrame);
      this.cardPublishFrame = null;
    }
    const d = this.cardDraft;
    if (!d) return;
    this.cardDraft = null;
    const s = this.snapshot.state;
    publishCardRevision(s.cards, d.cards, d.orderChanged ? null : d.ids);
    this.cardChangeIds = d.ids;
    // The new map has not left the client yet (set it before setState: a listener may read it at once).
    this.cardsShared = false;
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
    if (this.cardDraft) this.publishCards();
    this.cardsShared = true;
    return this.snapshot;
  };
  subscribe = (cb: () => void) => { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; };
  subscribeConnection = (cb: () => void) => { this.connectionListeners.add(cb); return () => { this.connectionListeners.delete(cb); }; };
  /** Watches the cards, woken from the host frames themselves (a microtask), never from an animation frame: Chromium
   * runs no animation frames for a hidden or covered window, and the readers that must act while the app is in the
   * background (P5-N notifications and the dock badge, S19) would otherwise hear nothing until the person comes back.
   * Wakes are coalesced: the first change after a quiet spell wakes the watcher at once, later ones at most once per
   * intervalMs (one timer), each with what changed since the last wake, so a reader can look at those cards only. Thread
   * lines (a streamed answer) never wake it unless the host also changed the thread's card. */
  watchCards = (cb: (changes: CardChanges) => void, opts: { intervalMs?: number } = {}) => {
    const w: CardWatcher = { cb, intervalMs: opts.intervalMs ?? CARD_WATCH_INTERVAL_MS, all: true, ids: new Set(), scheduled: false, last: -Infinity, timer: null };
    this.cardWatchers.add(w);
    this.wakeCardWatcher(w); // a first look at everything
    return () => {
      this.cardWatchers.delete(w);
      if (w.timer !== null) clearTimeout(w.timer);
    };
  };
  private runCardWatcher(w: CardWatcher) {
    w.scheduled = false;
    if (w.timer !== null) { clearTimeout(w.timer); w.timer = null; }
    if (!this.cardWatchers.has(w)) return;
    w.last = this.cardWakeAt = Date.now();
    const changes: CardChanges = { all: w.all, ids: w.ids };
    w.all = false;
    w.ids = new Set();
    w.cb(changes);
  }
  private wakeCardWatcher(w: CardWatcher) {
    if (w.scheduled) return;
    w.scheduled = true;
    const run = () => {
      if (!w.scheduled) return;
      // Only a watcher on the shared clock pulls its peers: a first look, or a watcher stopped before it ran, never wakes
      // the others early (review P2 on 3b043c9).
      const pulls = w.last !== -Infinity && this.cardWatchers.has(w);
      this.runCardWatcher(w);
      if (!pulls) return;
      // Watchers on the same interval that are waiting wake in this tick too (one read, one copy).
      for (const o of this.cardWatchers) if (o !== w && o.scheduled && o.timer !== null && o.intervalMs === w.intervalMs) this.runCardWatcher(o);
    };
    // A watcher's first look is at once; after that it follows the shared clock. Never longer than one interval: a wall
    // clock stepped back after the last wake must not hold the wake (review P3 on e7053fc).
    const last = w.last === -Infinity ? -Infinity : Math.max(w.last, this.cardWakeAt);
    const wait = Math.min(w.intervalMs, last + w.intervalMs - Date.now());
    if (wait <= 0) queueMicrotask(run);
    else w.timer = setTimeout(run, wait);
  }

  protected set(patch: Partial<HostSnapshot>) {
    const before = this.snapshot;
    this.snapshot = { ...this.snapshot, ...patch };
    if (this.cardWatchers.size > 0) {
      const a = before.state;
      const b = this.snapshot.state;
      const cards = a.cards !== b.cards;
      const other =
        a.bots !== b.bots || a.cardsCaughtUp !== b.cardsCaughtUp || a.cardsSubId !== b.cardsSubId || a.cardsResets !== b.cardsResets ||
        a.machinesReplaying !== b.machinesReplaying ||
        before.connection !== this.snapshot.connection || before.fromCache !== this.snapshot.fromCache;
      if ((cards || other) && !(cards && !other && this.cardChangeIds !== undefined)) {
        for (const w of this.cardWatchers) {
          w.all = true;
          this.wakeCardWatcher(w);
        }
      }
    }
    // At most one wake-up per animation frame (perf budget: a streamed answer sends many deltas per frame).
    // getSnapshot always returns the latest state; only the listeners wait. Without requestAnimationFrame (tests),
    // listeners run at once.
    if (typeof requestAnimationFrame !== "function") { this.notify(); return; }
    if (this.notifyScheduled) return;
    this.notifyScheduled = true;
    requestAnimationFrame(() => this.notifyNow());
  }
  /** Run a scheduled notify now (an animation frame that just published cards); the scheduled one then does nothing. */
  private notifyNow() {
    if (!this.notifyScheduled) return;
    this.notifyScheduled = false;
    this.notify();
  }
  private notify() {
    const perf = goat2PerfHook();
    const t0 = perf ? performance.now() : 0;
    // Listeners now see every tool-output delta received so far: a pending batch has nothing left to deliver.
    if (this.toolOutputTimer !== null) { clearTimeout(this.toolOutputTimer); this.toolOutputTimer = null; }
    for (const cb of this.listeners) cb();
    // mesh-30: how long the listeners (React's store reads and the renders they trigger) took.
    if (perf) perf("notify", { ms: performance.now() - t0, listeners: this.listeners.size });
  }
  /**
   * A tool-output delta (HostState.toolOutput): listeners wake at most once per TOOL_OUTPUT_BATCH_MS (PRD part3
   * toolcalls.md 6.6: tool output refreshes at most 10 times a second), or sooner with any other change.
   */
  protected setToolOutput(state: HostState) {
    this.snapshot = { ...this.snapshot, state };
    if (this.notifyScheduled || this.toolOutputTimer !== null) return;
    this.toolOutputTimer = setTimeout(() => { this.toolOutputTimer = null; this.notify(); }, TOOL_OUTPUT_BATCH_MS);
  }
  protected setState(state: HostState) { this.set({ state }); }

  protected override send(frame: ClientFrame) { this.transport.send(frame); }

  /** P1-01.5 (GOAT 1 #3472): the host refused this device. What it showed (cards, Bot chats, roster previews) leaves the
   * screen now and the cache, and the refusal is remembered until the host accepts this device (onState "open"). Like
   * v1's refuseConnection (keptPerComputerStore.ts:170-178): purge what was kept and start the reads over. */
  protected saveCache() {
    if (!this.cache || this.snapshot.accessRefused) return;
    const allCards = this.snapshot.state.cards;
    const cardList = Object.values(allCards);
    let cards: Record<string, ThreadCard>;
    if (cardList.length <= CACHE_CARDS_MAX) {
      cards = allCards;
      this.cardsShared = true;
    } else {
      const priority: ThreadCard[] = [];
      const running: ThreadCard[] = [];
      const rest: ThreadCard[] = [];
      for (const c of cardList) {
        if (c.kind === "bot" || Boolean(c.pinnedAt) || c.status === "needs_you" || (c.openAsks ?? 0) > 0 || (c.openResends ?? 0) > 0) {
          priority.push(c);
        } else if (c.status === "running") {
          // Running work next (docs/lanes/goat2_fleet_scale_100.md W5): at 100 machines the first paint after a
          // restart shows the threads in flight, not only the newest idle ones; waiting ones still come first.
          running.push(c);
        } else {
          rest.push(c);
        }
      }
      const byRecent = (a: ThreadCard, b: ThreadCard) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id);
      priority.sort(byRecent);
      running.sort(byRecent);
      rest.sort(byRecent);
      const selected = [...priority, ...running, ...rest].slice(0, CACHE_CARDS_MAX);
      cards = Object.fromEntries(selected.map((c) => [threadKey(c.id, c.machine), c]));
    }
    const lines: Record<string, LogLine[]> = {};
    const replayRules: Record<string, number> = {};
    const threadEntries = Object.values(this.snapshot.state.threads)
      .filter((t) => t.lines.length > 0)
      .sort((a, b) => {
        const ua = allCards[a.threadId]?.updatedAt ?? "";
        const ub = allCards[b.threadId]?.updatedAt ?? "";
        return ub.localeCompare(ua) || b.threadId.localeCompare(a.threadId);
      })
      .slice(0, CACHE_THREADS_MAX);
    for (const t of threadEntries) {
      lines[t.threadId] = t.lines.slice(-CACHE_LINES);
      if (t.replayRule !== undefined) replayRules[t.threadId] = t.replayRule;
    }
    this.cache.save({ cards, bots: this.snapshot.state.bots, lines, replayRules });
  }

  /** Send subscribe_thread for this view: from its cursor, or without one when its kept lines cannot be trusted. A
   * finished thread whose kept lines hold no input.accepted (kept under an older replay rule, or a cache tail cut inside
   * a long turn) would open with its question missing (G28), so it starts again from the host's replay start. Returns
   * the view to keep (emptied when it starts again). */
}
