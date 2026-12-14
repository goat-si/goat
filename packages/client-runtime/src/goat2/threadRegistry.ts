import type { MachineRef, RequestOpened, ThreadCard } from "@goat2/contracts-rs";
import type * as Effect from "effect/Effect";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import { makeLauncherOwnerIndex, type LauncherOwnerIndex } from "./launcherOwner.ts";
import type { makeGoat2Wire } from "./wire.ts";

export type Goat2Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface Goat2SubagentRecord {
  readonly subagentId: string;
  readonly origin: "provider_native" | "app_owned";
  readonly driver: string;
  readonly childThreadId: string | null;
  readonly runId: string | null;
  readonly childActiveRunId?: string | null;
  readonly active?: boolean;
  readonly title?: string | null;
}

export interface Goat2ThreadContext {
  appliedSeq: number;
  cwd: string;
  projectId: string | null;
  providerInstanceId?: string;
  openAsks: number;
  followUpMode?: string;
  queuedInputIds: Array<string>;
  checkpointTurns: Map<string, number>;
  subagents: Map<string, Goat2SubagentRecord>;
  openRequests: Map<string, RequestOpened>;
}

interface WireRegistry {
  readonly threads: Map<string, Goat2ThreadContext>;
  readonly projectRoots: Map<string, string>;
  readonly attachmentThreads: Map<string, string>;
  /** cardsByKey: every held card under its registry key (`cardRegistryKey`), in arrival order. */
  readonly cards: Map<string, ThreadCard>;
  readonly childCardListeners: Map<string, Set<() => void>>;
  readonly ownCardListeners: Map<string, Set<() => void>>;
  /** Where launchers live, over the cards held (launcherOwner.ts); kept current as cards arrive and leave. */
  launcherOwners: LauncherOwnerIndex;
  /** The host's environment id from phone_hello, matching shellMethod.ts launcher ownership resolution. */
  environmentId: string | undefined;
  /** Each held card's arrival ordinal: child lists keep the card map's order. */
  readonly cardOrder: Map<string, number>;
  nextCardOrder: number;
  /** parentsByChild: the child list (canonical parent key) each card is listed in now; a card is in at most one. */
  readonly parentsByChild: Map<string, string>;
  /** childrenByParent: the members of each child list, by registry key. */
  readonly childrenByParent: Map<string, Map<string, ThreadCard>>;
  /** The last `getGoat2ChildCards` answer per list, dropped whenever a member changes. */
  readonly childSelections: Map<string, ReadonlyArray<ThreadCard>>;
  /** Held cards per remote machine: a launcher machine's first or last card changes who owns its launches. */
  readonly nodeCardCounts: Map<string, number>;
  /** delegatedChildrenByLauncher: delegated cards naming a launcher machine, by launcher thread id. */
  readonly delegatedChildrenByLauncher: Map<string, Set<string>>;
  /** The same cards by the launcher machine they name (trimmed `launchedBy.environmentId`). */
  readonly delegatedChildrenByEnv: Map<string, Set<string>>;
}

const wireRegistries = new WeakMap<Goat2Wire, WireRegistry>();

const NO_CHILD_CARDS: ReadonlyArray<ThreadCard> = Object.freeze([]);

function makeLauncherOwners(wire: Goat2Wire, reg: WireRegistry): LauncherOwnerIndex {
  // Built from the live card map on its first question, then kept current by add/remove.
  return makeLauncherOwnerIndex(
    { [Symbol.iterator]: () => reg.cards.values() },
    { hostNodeId: wire.hostNodeId, environmentId: reg.environmentId },
  );
}

function registryFor(wire: Goat2Wire): WireRegistry {
  let reg = wireRegistries.get(wire);
  if (reg === undefined) {
    const created: Omit<WireRegistry, "launcherOwners"> & { launcherOwners?: LauncherOwnerIndex } = {
      threads: new Map(),
      projectRoots: new Map(),
      attachmentThreads: new Map(),
      cards: new Map(),
      childCardListeners: new Map(),
      ownCardListeners: new Map(),
      environmentId: undefined,
      cardOrder: new Map(),
      nextCardOrder: 0,
      parentsByChild: new Map(),
      childrenByParent: new Map(),
      childSelections: new Map(),
      nodeCardCounts: new Map(),
      delegatedChildrenByLauncher: new Map(),
      delegatedChildrenByEnv: new Map(),
    };
    created.launcherOwners = makeLauncherOwners(wire, created as WireRegistry);
    reg = created as WireRegistry;
    wireRegistries.set(wire, reg);
  }
  return reg;
}

export function recordGoat2EnvironmentId(wire: Goat2Wire, environmentId: string | undefined): void {
  const reg = registryFor(wire);
  const normalized = environmentId?.trim() || undefined;
  if (reg.environmentId === normalized) return;
  reg.environmentId = normalized;
  // Which launches are this host's own depends on its environment id: place every such launch again.
  reg.launcherOwners = makeLauncherOwners(wire, reg);
  const changes = newChildListChanges();
  const delegatedKeys = new Set<string>();
  for (const keys of reg.delegatedChildrenByLauncher.values()) for (const key of keys) delegatedKeys.add(key);
  for (const key of delegatedKeys) placeAgain(reg, key, changes);
  tellChildListReaders(reg, changes);
}

const cardRegistryKey = (threadId: string, machine?: MachineRef | null): string =>
  machine ? `${machine.nodeId}\0${threadId}` : threadId;

function cardOwnKey(card: ThreadCard): string {
  return card.machine ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id) : card.id;
}

function startHoldEqual(a: ThreadCard["startHold"], b: ThreadCard["startHold"]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.runId === b.runId && a.reason === b.reason && a.nativeTurnId === b.nativeTurnId;
}

function runStopEqual(a: ThreadCard["runStop"], b: ThreadCard["runStop"]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.runId === b.runId &&
    a.requestedAt === b.requestedAt &&
    a.unresponsiveAt === b.unresponsiveAt &&
    a.background === b.background
  );
}

function isRemoteDelegatedChild(card: ThreadCard): boolean {
  if (card.parent !== null) return false;
  const launcher = card.launchedBy;
  if (!launcher || launcher.via !== "delegate_task" || !launcher.threadId) return false;
  return launcher.kind === undefined || launcher.kind === null || launcher.kind === "launch";
}

/** Cards keyed like the registry (`cardRegistryKey`); a one-off read builds its own. */
export type Goat2CardMap = ReadonlyMap<string, ThreadCard>;

/**
 * The machine holding a delegated card's launcher (launcherOwner.ts; null: this host). A card without a launcher
 * machine is this host's, as older hosts leave it out for their own launches.
 */
function delegatedLauncherOwner(card: ThreadCard, owners: LauncherOwnerIndex): string | null | undefined {
  return card.launchedBy?.environmentId?.trim() ? owners.ownerOf(card.launchedBy, { machine: null }) : null;
}

/** The child-list key a reader's parent id names: a remote id in its one canonical encoding. */
function childListKey(parentThreadId: string): string {
  const remote = decodeRemoteMachineThreadId(parentThreadId);
  return remote ? encodeRemoteMachineThreadId(remote.nodeId, remote.threadId) : parentThreadId;
}

/**
 * The list key whose reader `selectGoat2ChildCards` answers with children of thread `threadId` on machine `nodeId`
 * (null: this host), or null when no parent id reads back as that pair (a local id that itself decodes as remote).
 */
function childListKeyOf(nodeId: string | null, threadId: string): string | null {
  if (nodeId === null) return decodeRemoteMachineThreadId(threadId) === null ? threadId : null;
  const key = encodeRemoteMachineThreadId(nodeId, threadId);
  const decoded = decodeRemoteMachineThreadId(key);
  return decoded !== null && decoded.nodeId === nodeId && decoded.threadId === threadId ? key : null;
}

/** The child list a held card belongs in, by the rules of `selectGoat2ChildCards`; null when in none. */
function childListOf(reg: WireRegistry, card: ThreadCard): string | null {
  const nodeId = card.machine?.nodeId ?? null;
  if (card.parent) {
    return typeof card.parent.threadId === "string" ? childListKeyOf(nodeId, card.parent.threadId) : null;
  }
  if (!isRemoteDelegatedChild(card)) return null;
  const launcherId = card.launchedBy!.threadId;
  const owner = delegatedLauncherOwner(card, reg.launcherOwners);
  if (owner === undefined) return null;
  // The launcher's own card on its machine is never its own child.
  if (nodeId === owner && card.id === launcherId) return null;
  return childListKeyOf(owner, launcherId);
}

/** A delegated card whose owner other cards decide (it names a launcher machine): its launcher id and machine. */
function launcherDependency(card: ThreadCard): { readonly launcherId: string; readonly env: string } | null {
  if (!isRemoteDelegatedChild(card)) return null;
  const env = card.launchedBy!.environmentId?.trim();
  return env ? { launcherId: card.launchedBy!.threadId, env } : null;
}

function addToSetIndex(index: Map<string, Set<string>>, at: string, key: string): void {
  let keys = index.get(at);
  if (keys === undefined) {
    keys = new Set();
    index.set(at, keys);
  }
  keys.add(key);
}

function deleteFromSetIndex(index: Map<string, Set<string>>, at: string, key: string): void {
  const keys = index.get(at);
  if (!keys) return;
  keys.delete(key);
  if (keys.size === 0) index.delete(at);
}

function indexLauncherDependency(reg: WireRegistry, key: string, card: ThreadCard): void {
  const dependency = launcherDependency(card);
  if (!dependency) return;
  addToSetIndex(reg.delegatedChildrenByLauncher, dependency.launcherId, key);
  addToSetIndex(reg.delegatedChildrenByEnv, dependency.env, key);
}

function unindexLauncherDependency(reg: WireRegistry, key: string, card: ThreadCard): void {
  const dependency = launcherDependency(card);
  if (!dependency) return;
  deleteFromSetIndex(reg.delegatedChildrenByLauncher, dependency.launcherId, key);
  deleteFromSetIndex(reg.delegatedChildrenByEnv, dependency.env, key);
}

/**
 * The child lists one registry change told about, and each one's members before the change first touched it: a list
 * that ends the change with the same card objects (a card that joined and left within one batch) is not told.
 */
interface ChildListChanges {
  readonly told: Set<string>;
  readonly before: Map<string, ReadonlyMap<string, ThreadCard> | undefined>;
}

function newChildListChanges(): ChildListChanges {
  return { told: new Set(), before: new Map() };
}

function touchChildList(reg: WireRegistry, changes: ChildListChanges, parentKey: string): void {
  if (changes.before.has(parentKey)) return;
  const members = reg.childrenByParent.get(parentKey);
  changes.before.set(parentKey, members ? new Map(members) : undefined);
}

function sameMembers(a: ReadonlyMap<string, ThreadCard> | undefined, b: ReadonlyMap<string, ThreadCard> | undefined): boolean {
  if ((a?.size ?? 0) !== (b?.size ?? 0)) return false;
  if (!a || !b) return true;
  for (const [key, card] of a) if (b.get(key) !== card) return false;
  return true;
}

function tellChildListReaders(reg: WireRegistry, changes: ChildListChanges): void {
  if (changes.told.size === 0) return;
  const keys = [...changes.told].filter(
    (parentKey) => !sameMembers(changes.before.get(parentKey), reg.childrenByParent.get(parentKey)),
  );
  if (keys.length > 0) notifyListenersForKeys(reg.childCardListeners, keys);
}

function detachChild(reg: WireRegistry, changes: ChildListChanges, parentKey: string, key: string): void {
  touchChildList(reg, changes, parentKey);
  const members = reg.childrenByParent.get(parentKey);
  members?.delete(key);
  if (members?.size === 0) reg.childrenByParent.delete(parentKey);
  reg.childSelections.delete(parentKey);
  reg.parentsByChild.delete(key);
  changes.told.add(parentKey);
}

function attachChild(reg: WireRegistry, changes: ChildListChanges, parentKey: string, key: string, card: ThreadCard): void {
  touchChildList(reg, changes, parentKey);
  let members = reg.childrenByParent.get(parentKey);
  if (members === undefined) {
    members = new Map();
    reg.childrenByParent.set(parentKey, members);
  }
  members.set(key, card);
  reg.childSelections.delete(parentKey);
  reg.parentsByChild.set(key, parentKey);
  changes.told.add(parentKey);
}

/**
 * Lists the card under `key` where it belongs now. A move changes two lists (both told); staying, the list holds the
 * newest card object and is told only when what a child row shows changed (`childCardViewEqual`).
 */
function placeCard(
  reg: WireRegistry,
  key: string,
  card: ThreadCard,
  previous: ThreadCard | undefined,
  changes: ChildListChanges,
): void {
  const from = reg.parentsByChild.get(key);
  const to = childListOf(reg, card) ?? undefined;
  if (from !== to) {
    if (from !== undefined) detachChild(reg, changes, from, key);
    if (to !== undefined) attachChild(reg, changes, to, key, card);
    return;
  }
  if (to === undefined || previous === card) return;
  touchChildList(reg, changes, to);
  reg.childrenByParent.get(to)?.set(key, card);
  reg.childSelections.delete(to);
  if (!childCardViewEqual(previous, card)) changes.told.add(to);
}

/** Lists a held card again after other cards changed who owns its launcher. */
function placeAgain(reg: WireRegistry, key: string, changes: ChildListChanges): void {
  const card = reg.cards.get(key);
  if (card) placeCard(reg, key, card, card, changes);
}

/**
 * A card with id `threadId` arrived or left, and when `flippedNode` is set it was that machine's first or last card:
 * the only launches whose owner can change are those naming that launcher id or that machine (launcherOwner.ts).
 */
function placeLaunchesAgain(
  reg: WireRegistry,
  threadId: string,
  flippedNode: string | null,
  changes: ChildListChanges,
): void {
  const byLauncher = reg.delegatedChildrenByLauncher.get(threadId);
  const byEnv = flippedNode === null ? undefined : reg.delegatedChildrenByEnv.get(flippedNode);
  if (!byLauncher && !byEnv) return;
  const keys = new Set<string>(byLauncher);
  if (byEnv) for (const key of byEnv) keys.add(key);
  for (const key of keys) placeAgain(reg, key, changes);
}

function goalEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function engineDriverEqual(
  a: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
  b: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
): boolean {
  if (a === b) return true;
  if (typeof a === "object" && a !== null && typeof b === "object" && b !== null) {
    return a.acpRegistry.agentId === b.acpRegistry.agentId;
  }
  return false;
}

function isRunningChildCard(card: ThreadCard): boolean {
  return !card.fenced && !card.archivedAt && (card.activeRunId != null || card.status === "running");
}

function childCardViewEqual(a: ThreadCard | undefined, b: ThreadCard | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const bothRunning = isRunningChildCard(a) && isRunningChildCard(b);
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.status === b.status &&
    a.activeRunId === b.activeRunId &&
    a.persistencePausedRunId === b.persistencePausedRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.latestRunCompletedAt === b.latestRunCompletedAt &&
    a.latestRunOutcome === b.latestRunOutcome &&
    (bothRunning || a.latestAnswerExcerpt === b.latestAnswerExcerpt) &&
    a.archivedAt === b.archivedAt &&
    Boolean(a.fenced) === Boolean(b.fenced) &&
    a.needsYou?.kind === b.needsYou?.kind &&
    a.openAsks === b.openAsks &&
    a.engine.providerInstanceId === b.engine.providerInstanceId &&
    a.engine.modelSelection.model === b.engine.modelSelection.model &&
    a.parent?.threadId === b.parent?.threadId &&
    a.launchedBy?.threadId === b.launchedBy?.threadId &&
    a.machine?.nodeId === b.machine?.nodeId
  );
}

function ownCardViewEqual(a: ThreadCard | undefined, b: ThreadCard | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.id === b.id &&
    a.cardSeq === b.cardSeq &&
    a.kind === b.kind &&
    a.botId === b.botId &&
    a.status === b.status &&
    a.activeRunId === b.activeRunId &&
    a.persistencePausedRunId === b.persistencePausedRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.appliedSeq === b.appliedSeq &&
    engineDriverEqual(a.engineRef?.driver, b.engineRef?.driver) &&
    a.engineRef?.id === b.engineRef?.id &&
    Boolean(a.fenced) === Boolean(b.fenced) &&
    a.fenced?.at === b.fenced?.at &&
    a.fenced?.reason === b.fenced?.reason &&
    startHoldEqual(a.startHold, b.startHold) &&
    runStopEqual(a.runStop, b.runStop) &&
    goalEqual(Reflect.get(a, "goal"), Reflect.get(b, "goal"))
  );
}

function notifyListenersForKeys(
  listenerMap: Map<string, Set<() => void>>,
  keys: Iterable<string>,
): void {
  const notified = new Set<() => void>();
  for (const key of keys) {
    const listeners = listenerMap.get(key);
    if (!listeners) continue;
    for (const listener of listeners) {
      if (notified.has(listener)) continue;
      notified.add(listener);
      listener();
    }
  }
}

export function recordGoat2ThreadCards(wire: Goat2Wire, cards: ReadonlyArray<ThreadCard>): void {
  if (cards.length === 0) return;
  const reg = registryFor(wire);
  const changedOwn = new Set<string>();
  const changes = newChildListChanges();
  for (const card of cards) {
    const key = cardRegistryKey(card.id, card.machine);
    const previous = reg.cards.get(key);
    reg.cards.set(key, card);
    if (!ownCardViewEqual(previous, card)) {
      changedOwn.add(cardOwnKey(card));
    }
    let flippedNode: string | null = null;
    if (previous === undefined) {
      // Index the arrival before anything asks the owner index (it builds from the live map on its first question).
      reg.cardOrder.set(key, reg.nextCardOrder++);
      reg.launcherOwners.add(card);
      if (card.machine) {
        const held = (reg.nodeCardCounts.get(card.machine.nodeId) ?? 0) + 1;
        reg.nodeCardCounts.set(card.machine.nodeId, held);
        if (held === 1) flippedNode = card.machine.nodeId;
      }
    } else {
      unindexLauncherDependency(reg, key, previous);
    }
    indexLauncherDependency(reg, key, card);
    placeCard(reg, key, card, previous, changes);
    // The same key keeps its id and machine, so only an arrival changes who owns other cards' launchers.
    if (previous === undefined) placeLaunchesAgain(reg, card.id, flippedNode, changes);
  }
  if (changedOwn.size > 0) notifyListenersForKeys(reg.ownCardListeners, changedOwn);
  tellChildListReaders(reg, changes);
}

export function recordGoat2ThreadCard(wire: Goat2Wire, card: ThreadCard): void {
  recordGoat2ThreadCards(wire, [card]);
}

export function removeGoat2ThreadCard(
  wire: Goat2Wire,
  threadId: string,
  machine?: MachineRef | null,
): void {
  const reg = wireRegistries.get(wire);
  if (!reg) return;
  const key = cardRegistryKey(threadId, machine);
  const previous = reg.cards.get(key);
  if (!previous) return;
  reg.cards.delete(key);
  reg.cardOrder.delete(key);
  reg.launcherOwners.remove(previous);
  let flippedNode: string | null = null;
  if (previous.machine) {
    const held = (reg.nodeCardCounts.get(previous.machine.nodeId) ?? 0) - 1;
    if (held > 0) reg.nodeCardCounts.set(previous.machine.nodeId, held);
    else {
      reg.nodeCardCounts.delete(previous.machine.nodeId);
      flippedNode = previous.machine.nodeId;
    }
  }
  unindexLauncherDependency(reg, key, previous);
  const changes = newChildListChanges();
  const from = reg.parentsByChild.get(key);
  if (from !== undefined) detachChild(reg, changes, from, key);
  placeLaunchesAgain(reg, previous.id, flippedNode, changes);
  notifyListenersForKeys(reg.ownCardListeners, [cardOwnKey(previous)]);
  tellChildListReaders(reg, changes);
}

export function clearGoat2ThreadCards(wire: Goat2Wire): void {
  const reg = wireRegistries.get(wire);
  if (!reg || reg.cards.size === 0) return;
  const parents = new Set<string>(reg.childrenByParent.keys());
  const ownKeys = new Set<string>();
  for (const card of reg.cards.values()) ownKeys.add(cardOwnKey(card));
  reg.cards.clear();
  reg.cardOrder.clear();
  reg.parentsByChild.clear();
  reg.childrenByParent.clear();
  reg.childSelections.clear();
  reg.nodeCardCounts.clear();
  reg.delegatedChildrenByLauncher.clear();
  reg.delegatedChildrenByEnv.clear();
  reg.launcherOwners = makeLauncherOwners(wire, reg);
  if (ownKeys.size > 0) notifyListenersForKeys(reg.ownCardListeners, ownKeys);
  if (parents.size > 0) notifyListenersForKeys(reg.childCardListeners, parents);
}

export function getGoat2ThreadCard(wire: Goat2Wire, threadId: string): ThreadCard | undefined {
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  const remote = decodeRemoteMachineThreadId(threadId);
  return reg.cards.get(
    remote ? cardRegistryKey(remote.threadId, { nodeId: remote.nodeId, name: remote.nodeId }) : threadId,
  );
}

export function onGoat2ThreadCardChange(
  wire: Goat2Wire,
  threadId: string,
  listener: () => void,
): () => void {
  const reg = registryFor(wire);
  let listeners = reg.ownCardListeners.get(threadId);
  if (listeners === undefined) {
    listeners = new Set();
    reg.ownCardListeners.set(threadId, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = wireRegistries.get(wire)?.ownCardListeners.get(threadId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      wireRegistries.get(wire)?.ownCardListeners.delete(threadId);
    }
  };
}

export function getGoat2ChildCards(wire: Goat2Wire, parentThreadId: string): ReadonlyArray<ThreadCard> {
  const reg = wireRegistries.get(wire);
  if (!reg) return NO_CHILD_CARDS;
  const key = childListKey(parentThreadId);
  const cached = reg.childSelections.get(key);
  if (cached) return cached;
  const members = reg.childrenByParent.get(key);
  if (!members) return NO_CHILD_CARDS;
  // The same list and order as `selectGoat2ChildCards` over the card map, built from this parent's members only.
  const order = (memberKey: string) => reg.cardOrder.get(memberKey) ?? 0;
  const selection = Object.freeze(
    [...members].sort(([a], [b]) => order(a) - order(b)).map(([, card]) => card),
  );
  reg.childSelections.set(key, selection);
  return selection;
}

/** Sizes of the child-card indexes (tests compare an incrementally kept registry with one rebuilt from its cards). */
export function inspectGoat2ChildCardIndex(wire: Goat2Wire): {
  readonly cards: number;
  readonly ordered: number;
  readonly placed: number;
  readonly parents: number;
  readonly members: number;
  readonly selections: number;
  readonly nodeCardCounts: ReadonlyArray<readonly [string, number]>;
  readonly delegatedByLauncher: number;
  readonly delegatedByEnv: number;
} {
  const reg = wireRegistries.get(wire);
  const total = (index: ReadonlyMap<string, { readonly size: number }> | undefined) =>
    [...(index?.values() ?? [])].reduce((sum, entry) => sum + entry.size, 0);
  return {
    cards: reg?.cards.size ?? 0,
    ordered: reg?.cardOrder.size ?? 0,
    placed: reg?.parentsByChild.size ?? 0,
    parents: reg?.childrenByParent.size ?? 0,
    members: total(reg?.childrenByParent),
    selections: reg?.childSelections.size ?? 0,
    nodeCardCounts: [...(reg?.nodeCardCounts ?? [])].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    delegatedByLauncher: total(reg?.delegatedChildrenByLauncher),
    delegatedByEnv: total(reg?.delegatedChildrenByEnv),
  };
}

/** `getGoat2ChildCards` over any card map, such as one a single read collected. */
export function selectGoat2ChildCards(
  cards: Goat2CardMap,
  parentThreadId: string,
  hostNodeId: string | undefined,
  environmentId?: string,
): ReadonlyArray<ThreadCard> {
  const remote = decodeRemoteMachineThreadId(parentThreadId);
  const rawParentId = remote ? remote.threadId : parentThreadId;
  const parentNodeId = remote ? remote.nodeId : null;
  const owners = makeLauncherOwnerIndex(cards.values(), { hostNodeId, environmentId });
  const result: Array<ThreadCard> = [];
  for (const card of cards.values()) {
    if (card.parent?.threadId === rawParentId && (card.machine?.nodeId ?? null) === parentNodeId) {
      result.push(card);
      continue;
    }
    if (
      isRemoteDelegatedChild(card) &&
      card.launchedBy?.threadId === rawParentId &&
      delegatedLauncherOwner(card, owners) === parentNodeId &&
      !((card.machine?.nodeId ?? null) === parentNodeId && card.id === rawParentId)
    ) {
      result.push(card);
    }
  }
  return result;
}

/** The registry's card map; empty until a cards subscription recorded a card. */
export function getGoat2CardMap(wire: Goat2Wire): Goat2CardMap {
  return wireRegistries.get(wire)?.cards ?? new Map();
}

/** The registry key a card is stored under, for maps built like the registry. */
export function goat2CardKey(threadId: string, machine?: MachineRef | null): string {
  return cardRegistryKey(threadId, machine);
}

export function onGoat2ChildCardsChange(
  wire: Goat2Wire,
  parentThreadId: string,
  listener: () => void,
): () => void {
  const reg = registryFor(wire);
  const key = childListKey(parentThreadId);
  let listeners = reg.childCardListeners.get(key);
  if (listeners === undefined) {
    listeners = new Set();
    reg.childCardListeners.set(key, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = wireRegistries.get(wire)?.childCardListeners.get(key);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      wireRegistries.get(wire)?.childCardListeners.delete(key);
    }
  };
}

function threadEntryFor(wire: Goat2Wire, threadId: string): Goat2ThreadContext {
  const reg = registryFor(wire);
  let entry = reg.threads.get(threadId);
  if (entry === undefined) {
    entry = {
      appliedSeq: 0,
      cwd: "",
      projectId: null,
      openAsks: 0,
      queuedInputIds: [],
      checkpointTurns: new Map(),
      subagents: new Map(),
      openRequests: new Map(),
    };
    reg.threads.set(threadId, entry);
  }
  return entry;
}

export function recordGoat2ThreadCardMeta(
  wire: Goat2Wire,
  input: {
    readonly threadId: string;
    readonly appliedSeq: number;
    readonly cwd: string;
    readonly projectId: string | null;
    readonly providerInstanceId?: string;
    readonly openAsks?: number;
    readonly followUpMode?: string;
  },
): void {
  const entry = threadEntryFor(wire, input.threadId);
  if (input.appliedSeq > entry.appliedSeq) entry.appliedSeq = input.appliedSeq;
  if (input.cwd.trim().length > 0) entry.cwd = input.cwd;
  entry.projectId = input.projectId;
  if (input.providerInstanceId !== undefined) entry.providerInstanceId = input.providerInstanceId;
  if (input.openAsks !== undefined) entry.openAsks = input.openAsks;
  if (input.followUpMode !== undefined) entry.followUpMode = input.followUpMode;
}

export function getGoat2ThreadProviderInstanceId(wire: Goat2Wire, threadId: string): string | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.providerInstanceId;
}

export function getGoat2ThreadFollowUpMode(wire: Goat2Wire, threadId: string): string | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.followUpMode;
}

export function removeGoat2ThreadMeta(wire: Goat2Wire, threadId: string): void {
  registryFor(wire).threads.delete(threadId);
}

export function recordGoat2ThreadSeq(wire: Goat2Wire, threadId: string, seq: number): void {
  const entry = threadEntryFor(wire, threadId);
  if (seq > entry.appliedSeq) entry.appliedSeq = seq;
}

export function getGoat2ThreadSeq(wire: Goat2Wire, threadId: string): number | undefined {
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  const threadSeq = reg.threads.get(threadId)?.appliedSeq ?? 0;
  const remote = decodeRemoteMachineThreadId(threadId);
  const remoteCardSeq =
    remote !== null
      ? (reg.cards.get(cardRegistryKey(remote.threadId, { nodeId: remote.nodeId, name: remote.nodeId }))?.appliedSeq ?? 0)
      : 0;
  const seq = Math.max(threadSeq, remoteCardSeq);
  return seq > 0 ? seq : undefined;
}

export function recordGoat2ThreadQueue(
  wire: Goat2Wire,
  threadId: string,
  queuedInputIds: ReadonlyArray<string>,
): void {
  threadEntryFor(wire, threadId).queuedInputIds = [...queuedInputIds];
}

export function getGoat2ThreadQueue(wire: Goat2Wire, threadId: string): ReadonlyArray<string> {
  return wireRegistries.get(wire)?.threads.get(threadId)?.queuedInputIds ?? [];
}

export function recordGoat2CheckpointTurn(
  wire: Goat2Wire,
  threadId: string,
  checkpointId: string,
  turn: number,
): void {
  threadEntryFor(wire, threadId).checkpointTurns.set(checkpointId, turn);
}

export function getGoat2CheckpointTurn(
  wire: Goat2Wire,
  threadId: string,
  checkpointId: string,
): number | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.checkpointTurns.get(checkpointId);
}

export function recordGoat2Subagent(
  wire: Goat2Wire,
  threadId: string,
  record: Goat2SubagentRecord,
): void {
  threadEntryFor(wire, threadId).subagents.set(record.subagentId, record);
}

export function getGoat2Subagent(
  wire: Goat2Wire,
  threadId: string,
  subagentId: string,
): Goat2SubagentRecord | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.subagents.get(subagentId);
}

export function getGoat2Subagents(
  wire: Goat2Wire,
  threadId: string,
): ReadonlyArray<Goat2SubagentRecord> {
  const map = wireRegistries.get(wire)?.threads.get(threadId)?.subagents;
  return map ? Array.from(map.values()) : [];
}

export function recordGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  request: RequestOpened,
): void {
  threadEntryFor(wire, threadId).openRequests.set(request.requestId, request);
}

export function clearGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  requestId: string,
): void {
  wireRegistries.get(wire)?.threads.get(threadId)?.openRequests.delete(requestId);
}

export function getGoat2OpenRequest(
  wire: Goat2Wire,
  threadId: string,
  requestId: string,
): RequestOpened | undefined {
  return wireRegistries.get(wire)?.threads.get(threadId)?.openRequests.get(requestId);
}

export function recordGoat2ProjectRoot(
  wire: Goat2Wire,
  projectId: string,
  workspaceRoot: string,
): void {
  if (workspaceRoot.trim().length > 0) {
    registryFor(wire).projectRoots.set(projectId, workspaceRoot);
  }
}

export function removeGoat2ProjectRoot(wire: Goat2Wire, projectId: string): void {
  wireRegistries.get(wire)?.projectRoots.delete(projectId);
}

export function getGoat2ProjectRoot(wire: Goat2Wire, projectId: string): string | undefined {
  const explicit = wireRegistries.get(wire)?.projectRoots.get(projectId);
  if (explicit !== undefined) return explicit;
  if (projectId.startsWith("goat2-folder:")) {
    const rest = projectId.slice("goat2-folder:".length).trim();
    return rest.length > 0 ? rest : undefined;
  }
  return undefined;
}

export function listGoat2ProjectRoots(
  wire: Goat2Wire,
): ReadonlyArray<{ readonly projectId: string; readonly workspaceRoot: string }> {
  const roots = wireRegistries.get(wire)?.projectRoots;
  if (!roots) return [];
  return Array.from(roots.entries(), ([projectId, workspaceRoot]) => ({
    projectId,
    workspaceRoot,
  }));
}

/** The card last recorded for a thread on this machine, or on machine `nodeId`. */
export function getGoat2RecordedCard(wire: Goat2Wire, threadId: string, nodeId?: string | null): ThreadCard | undefined {
  const key = nodeId ? `${nodeId}\0${threadId}` : threadId;
  return wireRegistries.get(wire)?.cards.get(key);
}

export function getGoat2ThreadCwd(wire: Goat2Wire, threadId: string): string | undefined {
  const entry = wireRegistries.get(wire)?.threads.get(threadId);
  if (!entry) return undefined;
  if (entry.cwd.trim().length > 0) return entry.cwd;
  if (entry.projectId !== null) return getGoat2ProjectRoot(wire, entry.projectId);
  return undefined;
}

export function getGoat2ThreadProjectId(wire: Goat2Wire, threadId: string): string | undefined {
  const entry = wireRegistries.get(wire)?.threads.get(threadId);
  if (!entry) return undefined;
  if (entry.projectId !== null && entry.projectId.trim().length > 0) {
    return entry.projectId.trim();
  }
  if (entry.cwd.trim().length > 0) {
    return `goat2-folder:${entry.cwd.trim()}`;
  }
  return undefined;
}

export function findGoat2ThreadIdByCwd(wire: Goat2Wire, cwd: string): string | undefined {
  const normalized = cwd.trim();
  if (normalized.length === 0) return undefined;
  const reg = wireRegistries.get(wire);
  if (!reg) return undefined;
  for (const [threadId, entry] of reg.threads) {
    if (entry.cwd === normalized && decodeRemoteMachineThreadId(threadId) === null) return threadId;
  }
  return undefined;
}

export function getGoat2ThreadOpenAsks(wire: Goat2Wire, threadId: string): number {
  return wireRegistries.get(wire)?.threads.get(threadId)?.openAsks ?? 0;
}

export function getGoat2KnownThreadIds(wire: Goat2Wire): ReadonlyArray<string> {
  const reg = wireRegistries.get(wire);
  return reg ? [...reg.threads.keys()] : [];
}

export function recordGoat2AttachmentThread(
  wire: Goat2Wire,
  attachmentId: string,
  threadId: string,
): void {
  if (attachmentId.trim().length > 0 && threadId.trim().length > 0) {
    registryFor(wire).attachmentThreads.set(attachmentId, threadId);
  }
}

export function getGoat2AttachmentThread(wire: Goat2Wire, attachmentId: string): string | undefined {
  return wireRegistries.get(wire)?.attachmentThreads.get(attachmentId);
}
