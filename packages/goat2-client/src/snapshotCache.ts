import type { CardCursor, FoldedTurnDigest, ThreadCard } from "@goat2/contracts-rs";
import { selectCachedCards, selectCachedThreads } from "./cardCache.ts";
import { isEndedCardStatus, sameCardValue } from "./cardSync.ts";
import { parseAccessRefusal, type HostAccessRefusal } from "./connectionLifecycle.ts";
import type { StoragePort, TimerPort } from "./ports.ts";
import { foldedTurnsFrom } from "./threadSync.ts";
import { utf8ByteLength } from "./utf8.ts";

export { utf8ByteLength };

export const SNAPSHOT_CACHE_DEBOUNCE_MS = 2_000;
export const SNAPSHOT_CACHE_IDLE_TIMEOUT_MS = 1_000;
export const SNAPSHOT_CACHE_LAZY_MS = 120_000;
export const CACHE_CARDS_MAX = 200;
export const CACHE_THREADS_MAX = 2;
export const SNAPSHOT_CACHE_MAX_BYTES = 256 * 1024;
const SNAPSHOT_CACHE_MAX_LINE_BYTES = 32 * 1024;

// Compact fingerprint for dirty-skip without retaining the full serialized payload in memory.
function digestCacheText(text: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 5381;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
    h2 = (((h2 << 5) + h2) ^ c) >>> 0;
  }
  const head = text.slice(0, 32);
  const tail = text.length > 32 ? text.slice(-32) : "";
  let h3 = 0x811c9dc5;
  for (let i = 0; i < head.length; i++) h3 = Math.imul(h3 ^ head.charCodeAt(i), 0x01000193) >>> 0;
  for (let i = 0; i < tail.length; i++) h3 = Math.imul(h3 ^ tail.charCodeAt(i), 0x01000193) >>> 0;
  return `${text.length}:${h1.toString(36)}:${h2.toString(36)}:${h3.toString(36)}`;
}

export interface IdlePort<Handle = unknown> {
  readonly request: (run: () => void, timeoutMs: number) => Handle | null;
  readonly cancel: (handle: Handle) => void;
}

export interface SnapshotCacheStoreOptions<TimerHandle, IdleHandle> {
  readonly key: string;
  readonly debounceMs: number;
  readonly storage: () => StoragePort;
  readonly timers: TimerPort<TimerHandle>;
  readonly idle?: IdlePort<IdleHandle>;
  readonly bindFlush?: (flush: () => void) => boolean;
}

export interface SnapshotCacheStore<Snapshot> {
  load(): Snapshot | null;
  save(snapshot: Snapshot): void;
  saveLazily(build: () => Snapshot | null): void;
  clear(): void;
  refusal(): HostAccessRefusal | null;
  setRefusal(reason: HostAccessRefusal | null): void;
  flush(): void;
}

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
  let lastWrittenDigest: string | null = null;

  const cancelScheduled = () => {
    if (timer !== null) { timers.clearTimeout(timer.handle); timer = null; }
    if (idleRun !== null && idle) { idle.cancel(idleRun.handle); idleRun = null; }
  };
  const dropLazy = () => {
    if (lazy !== null) timers.clearTimeout(lazy.timer);
    lazy = null;
  };
  const writeIfDirty = (snapshot: Snapshot) => {
    let text: string;
    try { text = JSON.stringify(snapshot); } catch { return; }
    const digest = digestCacheText(text);
    if (digest === lastWrittenDigest) return;
    try {
      storage().setItem(key, text);
      lastWrittenDigest = digest;
    } catch {
      /* best effort: keep previous digest so a later retry writes */
    }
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
    if (next !== null) writeIfDirty(next.snapshot);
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
    load: () => {
      try {
        const raw = storage().getItem(key);
        if (raw === null) return null;
        const parsed = JSON.parse(raw) as Snapshot | null;
        lastWrittenDigest = digestCacheText(raw);
        return parsed;
      } catch {
        return null;
      }
    },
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
      lastWrittenDigest = null;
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
  readonly replayRule?: number | undefined;
  readonly foldedTurns?: readonly FoldedTurnDigest[] | undefined;
  readonly eventLogId?: string | null | undefined;
}

export interface SnapshotCacheLimits {
  readonly cards: number;
  readonly threads: number;
  readonly lines: number;
  readonly maxBytes?: number;
}

export interface SnapshotCachePayload<C, B, Line> {
  cards: Record<string, C>;
  bots: B;
  lines: Record<string, Line[]>;
  replayRules: Record<string, number>;
  foldedTurns: Record<string, FoldedTurnDigest[]>;
  cardCursor?: CardCursor | null;
  cardEventLogId?: string | null;
  threadEventLogIds?: Record<string, string>;
}

/** Build URL query parameters carrying both `(resumeFrom, eventLogId)` for HTTP snapshot resume. */
export function buildSnapshotResumeQuery(cursor: {
  readonly sequence?: number | null | undefined;
  readonly eventLogId?: string | null | undefined;
}): Record<string, string> {
  const query: Record<string, string> = {};
  if (typeof cursor.sequence === "number" && Number.isFinite(cursor.sequence) && cursor.sequence >= 0) {
    query.resumeFrom = String(Math.floor(cursor.sequence));
  }
  const eventLogId = cursor.eventLogId?.trim();
  if (eventLogId) {
    query.eventLogId = eventLogId;
  }
  return query;
}

// Sheds whole oldest lines/threads (never mutates lines) so cold-start cursor resume stays lossless; `sharesCards` signals copy-on-write is needed on next card mutation.
export function buildSnapshotCachePayload<C extends ThreadCard, B, V extends CacheableThreadView<unknown>>(
  state: {
    readonly cards: Record<string, C>;
    readonly bots: B;
    readonly threads: Readonly<Record<string, V>>;
    readonly cardCursor?: CardCursor | null | undefined;
    readonly cardEventLogId?: string | null | undefined;
  },
  limits: SnapshotCacheLimits,
): { payload: SnapshotCachePayload<C, B, V["lines"][number]>; sharesCards: boolean } {
  const maxBytes = limits.maxBytes ?? SNAPSHOT_CACHE_MAX_BYTES;
  let cards = selectCachedCards(state.cards, limits.cards);
  const lines: Record<string, Array<V["lines"][number]>> = {};
  const replayRules: Record<string, number> = {};
  const foldedTurns: Record<string, FoldedTurnDigest[]> = {};
  const threadEventLogIds: Record<string, string> = {};
  const selectedViews = selectCachedThreads(Object.values(state.threads), state.cards, limits.threads);
  const viewById = new Map<string, V>();
  const keptOrder: string[] = [];

  const syncThreadMeta = (threadId: string, view: V, kept: Array<V["lines"][number]>) => {
    if (kept.length === 0) {
      delete lines[threadId];
      delete replayRules[threadId];
      delete foldedTurns[threadId];
      delete threadEventLogIds[threadId];
      return;
    }
    lines[threadId] = kept;
    if (view.replayRule !== undefined) replayRules[threadId] = view.replayRule;
    else delete replayRules[threadId];
    if (view.eventLogId) threadEventLogIds[threadId] = view.eventLogId;
    else delete threadEventLogIds[threadId];
    const first = kept[0] as { readonly seq?: unknown } | undefined;
    const digests = typeof first?.seq === "number" ? foldedTurnsFrom(view.foldedTurns, first.seq) : undefined;
    if (digests) foldedTurns[threadId] = digests;
    else delete foldedTurns[threadId];
  };

  for (const view of selectedViews) {
    const tail = view.lines.slice(-limits.lines);
    // Drop any oversized heavy line (tool outputs / inline blobs) by keeping only the unmodified contiguous suffix after it.
    let start = 0;
    for (let i = tail.length - 1; i >= 0; i--) {
      let lineBytes = 0;
      try { lineBytes = utf8ByteLength(JSON.stringify(tail[i])); } catch { lineBytes = SNAPSHOT_CACHE_MAX_LINE_BYTES + 1; }
      if (lineBytes > SNAPSHOT_CACHE_MAX_LINE_BYTES) {
        start = i + 1;
        break;
      }
    }
    const kept = start === 0 ? tail : tail.slice(start);
    if (kept.length === 0) continue;
    viewById.set(view.threadId, view);
    keptOrder.push(view.threadId);
    syncThreadMeta(view.threadId, view, kept);
  }

  const payload: SnapshotCachePayload<C, B, V["lines"][number]> = {
    cards,
    bots: state.bots,
    lines,
    replayRules,
    foldedTurns,
    ...(state.cardCursor != null ? { cardCursor: state.cardCursor } : {}),
    ...(state.cardEventLogId ? { cardEventLogId: state.cardEventLogId } : {}),
    ...(Object.keys(threadEventLogIds).length > 0 ? { threadEventLogIds } : {}),
  };
  const payloadBytes = () => {
    try { return utf8ByteLength(JSON.stringify(payload)); } catch { return maxBytes + 1; }
  };

  // Shed whole oldest lines from the largest cached thread first (tie-break oldest) until within maxBytes.
  while (payloadBytes() > maxBytes) {
    let targetId: string | null = null;
    let targetBytes = -1;
    for (let idx = keptOrder.length - 1; idx >= 0; idx--) {
      const id = keptOrder[idx];
      if (id === undefined) continue;
      const cur = lines[id];
      if (!cur || cur.length === 0) continue;
      let b = 0;
      try { b = utf8ByteLength(JSON.stringify(cur)); } catch { b = maxBytes + 1; }
      if (b > targetBytes) {
        targetBytes = b;
        targetId = id;
      }
    }
    if (targetId === null) break;
    const view = viewById.get(targetId);
    const current = lines[targetId];
    if (!view || !current) break;
    const nextCount = current.length <= 1 ? 0 : Math.floor(current.length / 2);
    const next = nextCount === 0 ? [] : current.slice(-nextCount);
    syncThreadMeta(targetId, view, next);
  }

  // If cards + bots alone exceed maxBytes, trim lowest-priority oldest cards until within budget.
  if (payloadBytes() > maxBytes) {
    let cardCount = Object.keys(cards).length;
    while (cardCount > 0 && payloadBytes() > maxBytes) {
      cardCount = cardCount <= 1 ? 0 : Math.floor(cardCount / 2);
      cards = cardCount === 0 ? ({} as Record<string, C>) : selectCachedCards(cards, cardCount);
      payload.cards = cards;
    }
  }

  return { payload, sharesCards: payload.cards === state.cards };
}

export interface CardDraft<C> {
  cards: Record<string, C>;
  ids: Set<string>;
  clearEnded: Map<string, C>;
  orderChanged: boolean;
}

// Copy-on-write when `publishedShared`; returns `reopened` if a thread ended and reopened in the same batch so transient state clears immediately.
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

export interface CardWatchClock<TimerHandle> {
  readonly watchers: Set<CardWatcherEntry<TimerHandle>>;
  wakeAt: number;
}

export interface CardWatchPorts<TimerHandle> extends TimerPort<TimerHandle> {
  readonly now: () => number;
  readonly queueMicrotask: (run: () => void) => void;
}

export function addCardWatcher<T>(clock: CardWatchClock<T>, cb: (changes: CardWatchChanges) => void, intervalMs: number, ports: CardWatchPorts<T>): () => void {
  const w: CardWatcherEntry<T> = { cb, intervalMs, all: true, ids: new Set(), scheduled: false, last: -Infinity, timer: null };
  clock.watchers.add(w);
  wakeCardWatcher(clock, w, ports);
  return () => {
    clock.watchers.delete(w);
    if (w.timer !== null) ports.clearTimeout(w.timer);
  };
}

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

export function shouldWakeAllCardWatchers(before: CardWatchSnapshot, after: CardWatchSnapshot, publishingDraft: boolean): boolean {
  const a = before.state;
  const b = after.state;
  const cards = a.cards !== b.cards;
  const other =
    a.bots !== b.bots || a.cardsCaughtUp !== b.cardsCaughtUp || a.cardsSubId !== b.cardsSubId || a.cardsResets !== b.cardsResets ||
    a.machinesReplaying !== b.machinesReplaying || before.connection !== after.connection || before.fromCache !== after.fromCache;
  return other || (cards && !publishingDraft);
}
