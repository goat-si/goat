// Which machine holds a card's launcher (`launchedBy`), as the client holds machines. Hosts name a launcher's machine
// by the id they know it by (a peer's Pen 2 node id), while this client keys machines by the id the host relays them
// under (`card.machine.nodeId`, often a device id) and knows its own host by the connection's node id; the two need
// not agree. Same rule as the web sidebar (apps/web/src/host/threadIdentity.ts resolveLauncherOwnerKey): a known
// remote machine keeps its launchers, anything else is this host's, except that a launcher thread found on exactly
// one remote machine (and not here) lives there, and one found on more than one machine (here and there, or on two
// others) is placed nowhere: it fails closed rather than fold under the wrong thread.
import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";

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
   * undefined when the launcher's machine is unknown and its thread id is held on more than one machine.
   */
  readonly ownerOf: (ref: LauncherRef, child: { readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }) => string | null | undefined;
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
 * Indexes `cards` on first need (one pass), so a batch that never meets an unknown launcher pays nothing; after
 * that `add` and `remove` keep it current one card at a time.
 */
export function makeLauncherOwnerIndex(cards: Iterable<HeldCard>, local: LocalLauncherIds = {}): LauncherOwnerIndex {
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
    if (holders === undefined) remoteHolders.set(card.id, (holders = new Set()));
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
      if (env === LOCAL_LAUNCHER_ENVIRONMENT_ID || env === local.hostNodeId || env === local.environmentId) return null;
      if (!built) build();
      if (cardsByNode.has(env)) return env;
      const holders = remoteHolders.get(ref.threadId);
      if (holders === undefined) return null;
      if (holders.size > 1 || localIds.has(ref.threadId)) return undefined;
      return holders.values().next().value;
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

/** A launcher parent a client may key a child under: a thread here (nodeId null) or on a remote machine. */
export interface LauncherParentRef {
  readonly threadId: string;
  readonly nodeId: string | null;
}

/**
 * What a change in the held cards (`changed`: cards that just arrived, still in `cards`, or just left, no longer in
 * it) can move. ownerOf reads which machines hold a launcher's thread id and which machines hold any card, so: the
 * remote cards launched by a changed card's thread id, and those whose launcher machine is a node that just got its
 * first card or lost its last. Every row each of them may have been or now be placed under is named (here, the
 * machine its host named, every machine holding that thread id), so old and new owners both read it again.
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
    if (card.machine && nodes.has(card.machine.nodeId) && !changedSet.has(card)) stillHeld.add(card.machine.nodeId);
  }
  const flipped = new Set([...nodes].filter((node) => !stillHeld.has(node)));
  const children: ThreadCard[] = [];
  const launcherIds = new Set<string>();
  const parents: LauncherParentRef[] = [];
  for (const card of held) {
    const launcher = card.launchedBy;
    if (!card.machine || !launcher?.threadId) continue;
    const env = launcher.environmentId?.trim() || null;
    if (!ids.has(launcher.threadId) && (env === null || !flipped.has(env))) continue;
    children.push(card);
    launcherIds.add(launcher.threadId);
    parents.push({ threadId: launcher.threadId, nodeId: null });
    if (env !== null) parents.push({ threadId: launcher.threadId, nodeId: env });
  }
  if (launcherIds.size === 0) return { children, parents };
  const holders = (card: HeldCard) => {
    if (launcherIds.has(card.id)) parents.push({ threadId: card.id, nodeId: card.machine?.nodeId ?? null });
  };
  for (const card of held) holders(card);
  for (const card of changed) holders(card);
  return { children, parents };
}
