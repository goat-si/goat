// Parity-Pair: crates/goat2-client-core/src/indexes/launcher.rs
// Platform-neutral push/1 card-cursor reconciliation, card-sync rules, WeakMap card revisions,
// timer-injected persistence throttle, and launcher ownership resolution.
import type { CardCursor, MachineRef, RemoteCardCursor, ThreadCard } from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";

/** Capability advertised in `phone_hello` when the host supports coalesced `cards_changed` + delta cursors. */
export const GOAT2_PUSH_CAPABILITY = "push/1";

/** Default coalescing window requested via `set_push` on paired phones. */
export const PHONE_PUSH_COALESCE_MS = 300;

/**
 * Merges a delta `cards_caught_up` cursor into `held`: adopts `delta.epoch` and `delta.cardSeq`,
 * and replaces or adds `delta.remotes` into `held.remotes` keyed by `nodeId` (sorted in code-unit
 * `nodeId` order). A host sends a whole cursor whenever a machine leaves, so nothing is removed here.
 */
export function mergeCardCursor(held: CardCursor | null, delta: CardCursor): CardCursor {
  const byNode = new Map<string, RemoteCardCursor>();
  for (const remote of held?.remotes ?? []) byNode.set(remote.nodeId, remote);
  for (const remote of delta.remotes ?? []) byNode.set(remote.nodeId, remote);
  const remotes = [...byNode.values()].sort((a, b) => (a.nodeId < b.nodeId ? -1 : a.nodeId > b.nodeId ? 1 : 0));
  return { epoch: delta.epoch, cardSeq: delta.cardSeq, ...(remotes.length > 0 ? { remotes } : {}) };
}

/**
 * Resolves the next held `CardCursor` on `cards_caught_up` for a `push/1`-aware client:
 * merges remotes when `delta === true`, otherwise returns `cursor` verbatim (preserving reference identity).
 */
export function applyCardCursorCaughtUp(
  held: CardCursor | null,
  cursor: CardCursor,
  delta?: boolean,
): CardCursor {
  return delta === true ? mergeCardCursor(held, cursor) : cursor;
}

/**
 * Drops one remote machine from `cursor.remotes` (on a machine-scoped `cards_reset`).
 * Returns the exact `cursor` reference when `cursor === null` or `nodeId` is not present.
 */
export function removeRemoteFromCardCursor(
  cursor: CardCursor | null,
  nodeId: string,
): CardCursor | null {
  if (cursor === null || !cursor.remotes?.some((remote) => remote.nodeId === nodeId)) {
    return cursor;
  }
  const remotes = cursor.remotes.filter((remote) => remote.nodeId !== nodeId);
  return { epoch: cursor.epoch, cardSeq: cursor.cardSeq, ...(remotes.length > 0 ? { remotes } : {}) };
}

/** True when `next` is strictly older than `previous` by `cardSeq` (equal `cardSeq` is accepted). */
export function isStaleCardUpdate(
  previous: Pick<ThreadCard, "cardSeq"> | undefined,
  next: Pick<ThreadCard, "cardSeq">,
): boolean {
  return previous !== undefined && previous.cardSeq > next.cardSeq;
}

function sameJsonValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!sameJsonValue(a[i], b[i])) return false;
    }
    return true;
  }
  if (Array.isArray(b)) return false;
  const recA = a as Record<string, unknown>;
  const recB = b as Record<string, unknown>;
  let countA = 0;
  for (const key in recA) {
    if (!Object.prototype.hasOwnProperty.call(recA, key)) continue;
    countA += 1;
    if (!Object.prototype.hasOwnProperty.call(recB, key)) return false;
    if (!sameJsonValue(recA[key], recB[key])) return false;
  }
  let countB = 0;
  for (const key in recB) {
    if (Object.prototype.hasOwnProperty.call(recB, key)) countB += 1;
  }
  return countA === countB;
}

/**
 * True when two cards share the exact same numeric `cardSeq` and identical field values.
 * Gated on numeric `cardSeq` so normal advancing updates exit in O(1) and partial test cards without `cardSeq` never short-circuit.
 */
export function sameCardValue(
  previous: Partial<Pick<ThreadCard, "cardSeq">> | undefined,
  next: Partial<Pick<ThreadCard, "cardSeq">>,
): boolean {
  if (previous === next) return true;
  if (previous === undefined) return false;
  if (typeof previous.cardSeq !== "number" || previous.cardSeq !== next.cardSeq) return false;
  return sameJsonValue(previous, next);
}

/** True when a card status means no run is currently live (`needs_you` keeps live run items). */
export function isEndedCardStatus(status: ThreadCard["status"]): boolean {
  return status === "idle" || status === "queued" || status === "failed";
}

/**
 * Every card the host has is here: caught up, and no machine's cards are being replayed after a
 * machine-scoped reset.
 */
export function cardsSettled(state: {
  readonly cardsCaughtUp: boolean;
  readonly machinesReplaying?: readonly string[] | undefined;
}): boolean {
  return state.cardsCaughtUp && (state.machinesReplaying?.length ?? 0) === 0;
}

// ---------------------------------------------------------------------------
// WeakMap card-map revision tracker (direct predecessor & changed-key deltas)
// ---------------------------------------------------------------------------

type CardRecord = Readonly<Record<string, ThreadCard>>;

export interface CardRevision {
  readonly token: object;
  readonly previous?: object;
  readonly ids?: readonly string[];
}

const cardRevisions = new WeakMap<CardRecord, CardRevision>();

function revisionOf(cards: CardRecord): CardRevision {
  let value = cardRevisions.get(cards);
  if (!value) {
    value = { token: {} };
    cardRevisions.set(cards, value);
  }
  return value;
}

/** Identity and direct predecessor of this publication, without retaining either card map. */
export function cardRevision(cards: CardRecord): Readonly<CardRevision> {
  return revisionOf(cards);
}

/** Record one publication without retaining its predecessor map. */
export function publishCardRevision(
  previous: CardRecord,
  next: CardRecord,
  ids: ReadonlySet<string> | null,
): void {
  if (previous === next || ids === null) {
    cardRevisions.delete(next);
    return;
  }
  cardRevisions.set(next, { token: {}, previous: revisionOf(previous).token, ids: [...ids] });
}

/** A published replacement map cannot change in place while observed. Unversioned maps carry no such guarantee. */
export function isPublishedReplacement(cards: CardRecord): boolean {
  return cardRevisions.get(cards)?.previous !== undefined;
}

/** Only direct immutable successors have an authoritative changed-key set. */
export function changedCardKeys(previous: CardRecord, next: CardRecord): readonly string[] | null {
  const old = cardRevisions.get(previous);
  const current = cardRevisions.get(next);
  return old && current && current.previous === old.token ? current.ids ?? null : null;
}

// ---------------------------------------------------------------------------
// Leading + trailing persistence throttle (over ambient-free TimerPort)
// ---------------------------------------------------------------------------

export interface PersistThrottle {
  readonly request: () => void;
  /** Writes a request still waiting for its window, then stops the timer. */
  readonly close: () => void;
}

/**
 * Runs `write` immediately when idle, then at most once per `everyMs` while requests keep arriving
 * (the trailing request of a cooling window runs when the window expires, or immediately on `close`).
 */
export function createPersistThrottle<Handle = unknown>(
  write: () => void,
  everyMs: number,
  timers: TimerPort<Handle>,
): PersistThrottle {
  let active = false;
  let cooling: Handle | undefined;
  let pending = false;
  const cool = () => {
    active = true;
    cooling = timers.setTimeout(() => {
      active = false;
      cooling = undefined;
      if (!pending) return;
      pending = false;
      write();
      cool();
    }, everyMs);
  };
  return {
    request: () => {
      if (active) {
        pending = true;
        return;
      }
      write();
      cool();
    },
    close: () => {
      if (active) {
        active = false;
        const handle = cooling as Handle;
        cooling = undefined;
        timers.clearTimeout(handle);
      }
      if (!pending) return;
      pending = false;
      write();
    },
  };
}

// ---------------------------------------------------------------------------
// Launcher ownership resolution & incremental delta propagation
// ---------------------------------------------------------------------------

/** The environment id the GOAT 2 web host gives its own machine. */
const LOCAL_LAUNCHER_ENVIRONMENT_ID = "goat2-local";

export interface LauncherRef {
  readonly threadId: string;
  readonly environmentId?: string | null | undefined;
}

type HeldCard = Pick<ThreadCard, "id"> & { readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined };

export interface LauncherOwnerIndex {
  /**
   * The node id of the machine that holds the launcher thread; null for the host this client is connected to;
   * undefined when the launcher's machine is unknown and its thread id is held on more than one machine, or on none
   * (an id this client cannot place is never taken for this host).
   */
  readonly ownerOf: (
    ref: LauncherRef,
    child: { readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined },
  ) => string | null | undefined;
  /**
   * The remote machine that holds the launcher thread, for a client that knows the launcher is not on its own host
   * (the ref names another machine): the named machine when this map holds its cards, else the one remote machine
   * holding the thread id; undefined otherwise. A same-id card of this host never answers.
   */
  readonly remoteOwnerOf: (ref: LauncherRef) => string | undefined;
  /** A card the indexed map now holds (call after adding it); free until the index is first read. */
  readonly add: (card: HeldCard) => void;
  /** A card the indexed map no longer holds (call after removing it). */
  readonly remove: (card: HeldCard) => void;
}

/** The ids this client's own host goes by. */
export interface LocalLauncherIds {
  readonly hostNodeId?: string | undefined;
  readonly environmentId?: string | undefined;
}

/**
 * Indexes `cards` on first need (one pass), so a batch that never meets an unknown launcher pays nothing;
 * after that `add` and `remove` keep it current one card at a time.
 */
export function makeLauncherOwnerIndex(
  cards: Iterable<HeldCard>,
  local: LocalLauncherIds = {},
): LauncherOwnerIndex {
  let built = false;
  const cardsByNode = new Map<string, number>();
  const localIds = new Set<string>();
  const remoteHolders = new Map<string, Set<string>>();
  const add = (card: HeldCard) => {
    if (!card.machine) {
      localIds.add(card.id);
      return;
    }
    const nodeId = card.machine.nodeId;
    cardsByNode.set(nodeId, (cardsByNode.get(nodeId) ?? 0) + 1);
    let holders = remoteHolders.get(card.id);
    if (holders === undefined) {
      holders = new Set();
      remoteHolders.set(card.id, holders);
    }
    holders.add(nodeId);
  };
  const build = () => {
    built = true;
    for (const card of cards) add(card);
  };
  return {
    ownerOf: (ref, child) => {
      const env = ref.environmentId?.trim() || null;
      if (env === null) return child.machine?.nodeId ?? null;
      if (env === LOCAL_LAUNCHER_ENVIRONMENT_ID || env === local.hostNodeId || env === local.environmentId) {
        return null;
      }
      if (!built) build();
      if (cardsByNode.has(env)) return env;
      const holders = remoteHolders.get(ref.threadId);
      if (holders === undefined) return localIds.has(ref.threadId) ? null : undefined;
      if (holders.size > 1 || localIds.has(ref.threadId)) return undefined;
      return holders.values().next().value;
    },
    remoteOwnerOf: (ref) => {
      const env = ref.environmentId?.trim() || null;
      if (!built) build();
      if (env !== null && cardsByNode.has(env)) return env;
      const holders = remoteHolders.get(ref.threadId);
      return holders?.size === 1 ? holders.values().next().value : undefined;
    },
    add: (card) => {
      if (built) add(card);
    },
    remove: (card) => {
      if (!built) return;
      if (!card.machine) {
        localIds.delete(card.id);
        return;
      }
      const nodeId = card.machine.nodeId;
      const count = (cardsByNode.get(nodeId) ?? 0) - 1;
      if (count > 0) cardsByNode.set(nodeId, count);
      else cardsByNode.delete(nodeId);
      const holders = remoteHolders.get(card.id);
      holders?.delete(nodeId);
      if (holders?.size === 0) remoteHolders.delete(card.id);
    },
  };
}

/** A launcher parent a client may key a child under: a thread here (`nodeId: null`) or on a remote machine. */
export interface LauncherParentRef {
  readonly threadId: string;
  readonly nodeId: string | null;
}

/**
 * Computes which launched children and candidate launcher parent rows must be re-evaluated when
 * `changed` cards arrive (still in `cards`) or leave (already removed from `cards`).
 */
export function launcherChange(
  cards: Iterable<ThreadCard>,
  changed: ReadonlyArray<HeldCard>,
): { readonly children: ReadonlyArray<ThreadCard>; readonly parents: ReadonlyArray<LauncherParentRef> } {
  if (changed.length === 0) return { children: [], parents: [] };
  const held = Array.isArray(cards) ? (cards as ReadonlyArray<ThreadCard>) : [...cards];
  const changedSet = new Set<HeldCard>(changed);
  const ids = new Set(changed.map((card) => card.id));
  const nodes = new Set(changed.flatMap((card) => (card.machine ? [card.machine.nodeId] : [])));
  const stillHeld = new Set<string>();
  for (const card of held) {
    if (card.machine && nodes.has(card.machine.nodeId) && !changedSet.has(card)) {
      stillHeld.add(card.machine.nodeId);
    }
  }
  const flipped = new Set([...nodes].filter((node) => !stillHeld.has(node)));
  const children: ThreadCard[] = [];
  const launcherIds = new Set<string>();
  const parents: LauncherParentRef[] = [];
  for (const card of held) {
    const launcher = card.launchedBy;
    if (!launcher?.threadId) continue;
    const env = launcher.environmentId?.trim() || null;
    if (!ids.has(launcher.threadId) && (env === null || !flipped.has(env))) continue;
    children.push(card);
    launcherIds.add(launcher.threadId);
    parents.push({ threadId: launcher.threadId, nodeId: null });
    if (env !== null) parents.push({ threadId: launcher.threadId, nodeId: env });
  }
  if (launcherIds.size === 0) return { children, parents };
  const holders = (card: HeldCard) => {
    if (launcherIds.has(card.id)) {
      parents.push({ threadId: card.id, nodeId: card.machine?.nodeId ?? null });
    }
  };
  for (const card of held) holders(card);
  for (const card of changed) holders(card);
  return { children, parents };
}
