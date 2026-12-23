// The published host snapshot's card draft, card watcher clock and local cache (web HostClient snapshot.ts / cache.ts),
// shared by every client. Pure: timers, the clock, idle callbacks and storage come in through ports, so the platform
// decides between localStorage, requestIdleCallback and pagehide (Web) or its own store and app state (phone).
import type { FoldedTurnDigest, ThreadCard } from "@goat2/contracts-rs";
import { selectCachedCards, selectCachedThreads } from "./cardCache.ts";
import { isEndedCardStatus, sameCardValue } from "./cardSync.ts";
import { parseAccessRefusal, type HostAccessRefusal } from "./connectionLifecycle.ts";
import type { StoragePort, TimerPort } from "./ports.ts";
import { loadStoredJson, saveStoredJson } from "./storage.ts";
import { foldedTurnsFrom } from "./threadSync.ts";

/** Trailing debounce window for synchronous cache writes (avoids main-thread stalls on reconnect bursts). */
export const SNAPSHOT_CACHE_DEBOUNCE_MS = 2_000;
/** How long a debounced write may wait for an idle moment before it runs anyway. */
export const SNAPSHOT_CACHE_IDLE_TIMEOUT_MS = 1_000;
/** How often a lazy save is written while requests keep coming (a steady card feed asks on every push). */
export const SNAPSHOT_CACHE_LAZY_MS = 30_000;
/** Maximum cards cached (waiting, running, pinned, bot, then the most recently updated ones; cardCache.ts). */
export const CACHE_CARDS_MAX = 200;
/** Maximum thread transcripts cached (never serializes up to 200 watched threads). */
export const CACHE_THREADS_MAX = 8;

/** An idle-time scheduler (Web: requestIdleCallback). `request` returns null when the platform has none right now. */
export interface IdlePort<Handle = unknown> {
  readonly request: (run: () => void, timeoutMs: number) => Handle | null;
  readonly cancel: (handle: Handle) => void;
}

export interface SnapshotCacheStoreOptions<TimerHandle, IdleHandle> {
  readonly key: string;
  /** 0 or less writes each save at once. */
  readonly debounceMs: number;
  /** Looked up on every access: a platform whose store is missing or blocked throws here, and the cache shrugs. */
  readonly storage: () => StoragePort;
  readonly timers: TimerPort<TimerHandle>;
  readonly idle?: IdlePort<IdleHandle>;
  /** Registers `flush` to run before the page or app goes away (Web: pagehide). Asked on each deferred save until it
   * returns true. */
  readonly bindFlush?: (flush: () => void) => boolean;
}

export interface SnapshotCacheStore<Snapshot> {
  load(): Snapshot | null;
  save(snapshot: Snapshot): void;
  /** Builds and writes at most once per SNAPSHOT_CACHE_LAZY_MS; null from build keeps the stored copy. */
  saveLazily(build: () => Snapshot | null): void;
  /** Drops the pending write and what is stored (a host that refused this device, P1-01.5). */
  clear(): void;
  /** The refusal remembered across restarts, offline too, until the host accepts this device again. */
  refusal(): HostAccessRefusal | null;
  setRefusal(reason: HostAccessRefusal | null): void;
  /** Writes the pending snapshot now. */
  flush(): void;
}

/**
 * A best-effort snapshot cache under `key` (its refusal under `key.refused`): saves are coalesced into one write
 * `debounceMs` after the last one, in an idle moment when the platform offers one. Nothing it does throws.
 */
export function createSnapshotCacheStore<Snapshot, TimerHandle = unknown, IdleHandle = unknown>(
  opts: SnapshotCacheStoreOptions<TimerHandle, IdleHandle>,
): SnapshotCacheStore<Snapshot> {
  const { key, debounceMs, storage, timers, idle, bindFlush } = opts;
  const refusalKey = `${key}.refused`;
  let pending: { snapshot: Snapshot } | null = null;
  let timer: { handle: TimerHandle } | null = null;
  let idleRun: { handle: IdleHandle } | null = null;
  let flushBound = false;
  let lazy: { build: () => Snapshot | null; timer: TimerHandle } | null = null;

  const cancelScheduled = () => {
    if (timer !== null) { timers.clearTimeout(timer.handle); timer = null; }
    if (idleRun !== null && idle) { idle.cancel(idleRun.handle); idleRun = null; }
  };
  const dropLazy = () => {
    if (lazy !== null) timers.clearTimeout(lazy.timer);
    lazy = null;
  };
  const flush = () => {
    cancelScheduled();
    // A waiting lazy save is newer than the pending snapshot (a direct save drops the lazy one before it).
    const waiting = lazy;
    dropLazy();
    let built: Snapshot | null = null;
    try { built = waiting?.build() ?? null; } catch { /* best effort: the stored copy stays, and the next save tries again */ }
    const next = built !== null ? { snapshot: built } : pending;
    pending = null;
    if (next !== null) saveStoredJson(storage, key, next.snapshot);
  };
  const bind = () => { if (!flushBound && bindFlush) flushBound = bindFlush(flush); };
  const attempt = (op: (port: StoragePort) => void) => { try { op(storage()); } catch { /* best effort */ } };
  const runWhenIdle = () => {
    timer = null;
    const handle = idle?.request(() => { idleRun = null; flush(); }, SNAPSHOT_CACHE_IDLE_TIMEOUT_MS) ?? null;
    if (handle === null) flush();
    else idleRun = { handle };
  };

  return {
    load: () => loadStoredJson<Snapshot | null>(storage, key, () => null),
    save(snapshot) {
      pending = { snapshot };
      // This snapshot is newer than anything a waiting lazy save was asked for.
      dropLazy();
      if (debounceMs <= 0) { flush(); return; }
      bind();
      cancelScheduled();
      timer = { handle: timers.setTimeout(runWhenIdle, debounceMs) };
    },
    saveLazily(build) {
      bind();
      if (lazy !== null) lazy.build = build;
      else lazy = { build, timer: timers.setTimeout(runWhenIdle, SNAPSHOT_CACHE_LAZY_MS) };
    },
    clear() {
      pending = null;
      dropLazy();
      cancelScheduled();
      attempt((port) => port.removeItem(key));
    },
    refusal() {
      try { return parseAccessRefusal(storage().getItem(refusalKey)); } catch { return null; }
    },
    setRefusal(reason) {
      attempt((port) => { if (reason) port.setItem(refusalKey, reason); else port.removeItem(refusalKey); });
    },
    flush,
  };
}

export interface CacheableThreadView<Line> {
  readonly threadId: string;
  readonly lines: readonly Line[];
  /** The host replay rule the lines were kept under (thread_caught_up replayRule; G28). */
  readonly replayRule?: number | undefined;
  /** Settled turns the replay folded (Perf-R6a): a cursor resume never sends their lines again, so they go with them. */
  readonly foldedTurns?: readonly FoldedTurnDigest[] | undefined;
}

export interface SnapshotCacheLimits {
  readonly cards: number;
  readonly threads: number;
  /** Lines kept per cached thread (its last ones). */
  readonly lines: number;
}

export interface SnapshotCachePayload<C, B, Line> {
  cards: Record<string, C>;
  bots: B;
  lines: Record<string, Line[]>;
  replayRules: Record<string, number>;
  foldedTurns: Record<string, FoldedTurnDigest[]>;
}

/**
 * What a client caches of its state: the cards selectCachedCards keeps, the bots, and the last lines of the newest
 * threads with their replay rules and the folded-turn digests that reach those lines. `sharesCards` is true when the
 * payload holds the state's own card map, which then left the client (a later card must copy it first).
 */
export function buildSnapshotCachePayload<C extends ThreadCard, B, V extends CacheableThreadView<unknown>>(
  state: { readonly cards: Record<string, C>; readonly bots: B; readonly threads: Readonly<Record<string, V>> },
  limits: SnapshotCacheLimits,
): { payload: SnapshotCachePayload<C, B, V["lines"][number]>; sharesCards: boolean } {
  const cards = selectCachedCards(state.cards, limits.cards);
  const lines: Record<string, Array<V["lines"][number]>> = {};
  const replayRules: Record<string, number> = {};
  const foldedTurns: Record<string, FoldedTurnDigest[]> = {};
  for (const view of selectCachedThreads(Object.values(state.threads), state.cards, limits.threads)) {
    const kept = view.lines.slice(-limits.lines);
    lines[view.threadId] = kept;
    if (view.replayRule !== undefined) replayRules[view.threadId] = view.replayRule;
    const first = kept[0] as { readonly seq?: unknown } | undefined;
    const digests = typeof first?.seq === "number" ? foldedTurnsFrom(view.foldedTurns, first.seq) : undefined;
    if (digests) foldedTurns[view.threadId] = digests;
  }
  return { payload: { cards, bots: state.bots, lines, replayRules, foldedTurns }, sharesCards: cards === state.cards };
}

/**
 * Card frames go into a private draft map published at most once per frame. The draft copies the published map on its
 * first write only if that map left the client (copy on write); `ids` are the cards written, `orderChanged` is set
 * when a card arrived or left, and `clearEnded` holds the cards that ended in this batch (their run's transient state
 * is cleared at publish).
 */
export interface CardDraft<C> {
  cards: Record<string, C>;
  ids: Set<string>;
  clearEnded: Map<string, C>;
  orderChanged: boolean;
}

/**
 * Writes `card` (null removes it) into the draft, starting one from `published` when there is none. Null when the
 * write changes nothing. `reopened` is the ended card whose thread became active again inside the same batch: its
 * stale transient state must be cleared now, before the new run's frames arrive.
 */
export function stageCardWrite<C extends Pick<ThreadCard, "status"> & Partial<Pick<ThreadCard, "cardSeq">>>(
  draft: CardDraft<C> | null,
  published: Record<string, C>,
  publishedShared: boolean,
  id: string,
  card: C | null,
): { draft: CardDraft<C>; reopened: C | null } | null {
  const prev = (draft?.cards ?? published)[id];
  if (card === null ? prev === undefined : prev === card || sameCardValue(prev, card)) return null;
  const d = draft ?? { cards: publishedShared ? { ...published } : published, ids: new Set<string>(), clearEnded: new Map<string, C>(), orderChanged: false };
  if (prev === undefined || card === null) d.orderChanged = true;
  if (card) d.cards[id] = card;
  else delete d.cards[id];
  d.ids.add(id);
  let reopened: C | null = null;
  if (card && isEndedCardStatus(card.status)) {
    if (!prev || !isEndedCardStatus(prev.status)) d.clearEnded.set(id, card);
  } else {
    reopened = d.clearEnded.get(id) ?? null;
    d.clearEnded.delete(id);
  }
  return { draft: d, reopened };
}

/** What changed since a card watcher last ran: the cards changed one by one, or all = true to look at everything. */
export interface CardWatchChanges {
  readonly all: boolean;
  readonly ids: ReadonlySet<string>;
}

export interface CardWatcherEntry<TimerHandle> {
  readonly cb: (changes: CardWatchChanges) => void;
  readonly intervalMs: number;
  all: boolean;
  ids: Set<string>;
  scheduled: boolean;
  last: number;
  timer: TimerHandle | null;
}

/** The card watchers and their shared clock: when any of them last woke. */
export interface CardWatchClock<TimerHandle> {
  readonly watchers: Set<CardWatcherEntry<TimerHandle>>;
  wakeAt: number;
}

export interface CardWatchPorts<TimerHandle> extends TimerPort<TimerHandle> {
  readonly now: () => number;
  readonly queueMicrotask: (run: () => void) => void;
}

/**
 * Adds a card watcher: a first look at everything at once (a microtask), then wakes coalesced to at most one per
 * `intervalMs`, on the clock the watchers share. Returns its stop function.
 */
export function addCardWatcher<T>(clock: CardWatchClock<T>, cb: (changes: CardWatchChanges) => void, intervalMs: number, ports: CardWatchPorts<T>): () => void {
  const w: CardWatcherEntry<T> = { cb, intervalMs, all: true, ids: new Set(), scheduled: false, last: -Infinity, timer: null };
  clock.watchers.add(w);
  wakeCardWatcher(clock, w, ports);
  return () => {
    clock.watchers.delete(w);
    if (w.timer !== null) ports.clearTimeout(w.timer);
  };
}

/** Tells every watcher that card `id` changed, or that everything did (`id` null), and wakes it. */
export function markCardWatchers<T>(clock: CardWatchClock<T>, id: string | null, ports: CardWatchPorts<T>): void {
  for (const w of clock.watchers) {
    if (id === null) w.all = true;
    else if (!w.all) w.ids.add(id);
    wakeCardWatcher(clock, w, ports);
  }
}

function runCardWatcher<T>(clock: CardWatchClock<T>, w: CardWatcherEntry<T>, ports: CardWatchPorts<T>): void {
  w.scheduled = false;
  if (w.timer !== null) { ports.clearTimeout(w.timer); w.timer = null; }
  if (!clock.watchers.has(w)) return;
  w.last = clock.wakeAt = ports.now();
  const changes: CardWatchChanges = { all: w.all, ids: w.ids };
  w.all = false;
  w.ids = new Set();
  w.cb(changes);
}

/** Schedules one wake of `w` unless one is pending. */
export function wakeCardWatcher<T>(clock: CardWatchClock<T>, w: CardWatcherEntry<T>, ports: CardWatchPorts<T>): void {
  if (w.scheduled) return;
  w.scheduled = true;
  const run = () => {
    if (!w.scheduled) return;
    // Only a watcher on the shared clock pulls its peers: a first look, or a watcher stopped before it ran, never wakes
    // the others early.
    const pulls = w.last !== -Infinity && clock.watchers.has(w);
    runCardWatcher(clock, w, ports);
    if (!pulls) return;
    for (const o of clock.watchers) if (o !== w && o.scheduled && o.timer !== null && o.intervalMs === w.intervalMs) runCardWatcher(clock, o, ports);
  };
  // Never longer than one interval: a wall clock stepped back after the last wake must not hold the wake.
  const last = w.last === -Infinity ? -Infinity : Math.max(w.last, clock.wakeAt);
  const wait = Math.min(w.intervalMs, last + w.intervalMs - ports.now());
  if (wait <= 0) ports.queueMicrotask(run);
  else w.timer = ports.setTimeout(run, wait);
}

interface CardWatchSnapshot {
  readonly state: {
    readonly cards: unknown;
    readonly bots: unknown;
    readonly cardsCaughtUp: unknown;
    readonly cardsSubId: unknown;
    readonly cardsResets?: unknown;
    readonly machinesReplaying?: unknown;
  };
  readonly connection: unknown;
  readonly fromCache: unknown;
}

/**
 * Whether a snapshot change sends every card watcher back to look at everything: the cards, bots, catch-up or
 * subscription state, connection or cache flag moved. A published card draft (`publishingDraft`) that changed only
 * the cards already woke them with its ids.
 */
export function shouldWakeAllCardWatchers(before: CardWatchSnapshot, after: CardWatchSnapshot, publishingDraft: boolean): boolean {
  const a = before.state;
  const b = after.state;
  const cards = a.cards !== b.cards;
  const other =
    a.bots !== b.bots || a.cardsCaughtUp !== b.cardsCaughtUp || a.cardsSubId !== b.cardsSubId || a.cardsResets !== b.cardsResets ||
    a.machinesReplaying !== b.machinesReplaying || before.connection !== after.connection || before.fromCache !== after.fromCache;
  return other || (cards && !publishingDraft);
}
