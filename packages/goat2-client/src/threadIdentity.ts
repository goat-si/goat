// Parity-Pair: crates/goat2-client-core/src/indexes/remote_id.rs
// Two persisted encodings stay distinct: store keys (`:remote:["<nodeId>","<threadId>"]`) and phone runtime ids (`goat2-remote:<encoded nodeId>:<threadId>`).
import type { EngineRef, MachineRef, TurnItem } from "@goat2/contracts-rs";
import { makeLauncherOwnerIndex, type LauncherOwnerIndex } from "./cardSync.ts";

export const REMOTE_MACHINE_ID_PREFIX = "goat2-remote:";

export function encodeRemoteMachineThreadId(nodeId: string, threadId: string): string {
  return `${REMOTE_MACHINE_ID_PREFIX}${encodeURIComponent(nodeId)}:${threadId}`;
}

export function decodeRemoteMachineThreadId(id: string): { readonly nodeId: string; readonly threadId: string } | null {
  if (!id.startsWith(REMOTE_MACHINE_ID_PREFIX)) return null;
  const rest = id.slice(REMOTE_MACHINE_ID_PREFIX.length);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  try {
    const nodeId = decodeURIComponent(rest.slice(0, sep));
    const threadId = rest.slice(sep + 1);
    return nodeId.length > 0 && threadId.length > 0 ? { nodeId, threadId } : null;
  } catch {
    return null;
  }
}

export function scopeRemoteTurnItem(item: TurnItem, threadId: string): TurnItem {
  const remote = decodeRemoteMachineThreadId(threadId);
  return remote && item.threadId === remote.threadId ? { ...item, threadId } : item;
}

// ':' is forbidden in local store thread IDs. JSON encodes both parts without delimiter collisions.
const REMOTE_PREFIX = ":remote:";
export function threadKey(threadId: string, machine?: Pick<MachineRef, "nodeId"> | null): string {
  return machine ? REMOTE_PREFIX + JSON.stringify([machine.nodeId, threadId]) : threadId;
}

export function threadKeyParts(key: string): { nodeId: string; threadId: string } | null {
  if (!key.startsWith(REMOTE_PREFIX)) return null;
  try {
    const parts: unknown = JSON.parse(key.slice(REMOTE_PREFIX.length));
    if (Array.isArray(parts) && parts.length === 2 && typeof parts[0] === "string" && typeof parts[1] === "string") {
      return { nodeId: parts[0], threadId: parts[1] };
    }
  } catch { /* Not a remote key. */ }
  return null;
}

export const LOCAL_HOST_ENVIRONMENT_ID = "goat2-local";

type HeldCardLike = { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined };

const launcherOwnerIndexes = new WeakMap<object, LauncherOwnerIndex>();

function launcherOwnerIndexOf(cards: Readonly<Record<string, HeldCardLike | undefined>>): LauncherOwnerIndex {
  let index = launcherOwnerIndexes.get(cards);
  if (index === undefined) {
    const held = function* () {
      for (const key in cards) {
        const card = cards[key];
        if (card) yield card;
      }
    };
    index = makeLauncherOwnerIndex(held(), { environmentId: LOCAL_HOST_ENVIRONMENT_ID });
    launcherOwnerIndexes.set(cards, index);
  }
  return index;
}

// Returns null for this machine, a remote nodeId, or undefined (fail closed) when unplaceable/ambiguous.
// When `localNodeId` is known, another machine's environmentId never falls back to a same-id local card.
export function resolveLauncherOwnerNode(
  child: { readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined },
  ref: { readonly threadId: string; readonly environmentId?: string | null | undefined },
  cards: Readonly<Record<string, HeldCardLike | undefined>>,
  localNodeId?: string | null,
): string | null | undefined {
  const rawEnvId = ref.environmentId?.trim() || null;
  if (rawEnvId === null) return child.machine?.nodeId ?? null;
  if (rawEnvId === LOCAL_HOST_ENVIRONMENT_ID) return null;
  if (localNodeId !== undefined) {
    if (localNodeId !== null && rawEnvId === localNodeId) return null;
    return launcherOwnerIndexOf(cards).remoteOwnerOf(ref);
  }
  const owner = launcherOwnerIndexOf(cards).ownerOf(ref, child);
  if (owner === rawEnvId) return owner;
  const local = cards[ref.threadId];
  if (local && !local.machine) return null;
  return owner === null ? undefined : owner;
}

export function resolveParentScope(
  parentThreadId: string,
  cards: Readonly<Record<string, { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined } | undefined>>,
  parentCard?: { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined } | null,
): { readonly rawId: string; readonly nodeId: string | null } {
  if (parentCard) return { rawId: parentCard.id, nodeId: parentCard.machine?.nodeId ?? null };
  const byKey = cards[parentThreadId];
  if (byKey) return { rawId: byKey.id, nodeId: byKey.machine?.nodeId ?? null };
  const parts = threadKeyParts(parentThreadId);
  if (parts) return { rawId: parts.threadId, nodeId: parts.nodeId };
  return { rawId: parentThreadId, nodeId: null };
}

export function resolveLauncherOwnerKey<C extends HeldCardLike>(
  child: Pick<C, "machine">,
  ref: { readonly threadId: string; readonly environmentId?: string | null | undefined },
  cards: Readonly<Record<string, C | undefined>>,
  localNodeId?: string | null,
): string {
  const owner = resolveLauncherOwnerNode(child, ref, cards, localNodeId);
  if (owner === undefined) return threadKey(ref.threadId, { nodeId: ref.environmentId?.trim() ?? "" });
  return owner === null ? ref.threadId : threadKey(ref.threadId, { nodeId: owner });
}

export function matchesThreadParent<C extends {
  readonly id: string;
  readonly archivedAt?: string | null;
  readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined;
  readonly parent?: { readonly threadId: string } | null | undefined;
  readonly launchedBy?: {
    readonly threadId: string;
    readonly environmentId?: string | null | undefined;
    readonly kind?: string | null | undefined;
    readonly via?: string | null | undefined;
  } | null | undefined;
}>(
  candidate: C,
  parentThreadId: string,
  cards: Readonly<Record<string, C | undefined>>,
  options?: {
    readonly parentCard?: C | null | undefined;
    readonly matchMode?: "direct_or_delegated" | "launched_non_delegated" | "any";
    readonly localNodeId?: string | null | undefined;
  },
): boolean {
  const scope = resolveParentScope(parentThreadId, cards, options?.parentCard);
  const parentKey = scope.nodeId ? threadKey(scope.rawId, { nodeId: scope.nodeId }) : scope.rawId;
  if (threadKey(candidate.id, candidate.machine) === parentKey) return false;
  const mode = options?.matchMode ?? "direct_or_delegated";

  if (mode !== "launched_non_delegated" && candidate.parent?.threadId === scope.rawId) {
    return (candidate.machine?.nodeId ?? null) === scope.nodeId;
  }
  const launched = candidate.launchedBy ?? null;
  if (!launched || launched.threadId !== scope.rawId) return false;
  if (mode === "direct_or_delegated" && launched.via !== "delegate_task") return false;
  if (mode === "launched_non_delegated") {
    if (candidate.parent !== null) return false;
    if (launched.via === "delegate_task") return false;
    if (launched.kind !== undefined && launched.kind !== null && launched.kind !== "launch") return false;
  }

  const rawEnvId = launched.environmentId?.trim() || null;
  // A launcher named by the parent's own node id is that parent, whether or not the map holds its card.
  if (rawEnvId !== null && scope.nodeId !== null && rawEnvId === scope.nodeId) return true;
  return resolveLauncherOwnerNode(candidate, launched, cards, options?.localNodeId) === scope.nodeId;
}

export function findThreadCard<C extends { readonly id: string; readonly machine?: unknown }>(
  cards: Readonly<Record<string, C>>,
  threadId: string,
): C | null {
  const direct = cards[threadId];
  if (direct) return direct;
  if (threadId.startsWith(REMOTE_PREFIX)) return null;
  for (const key in cards) {
    const card = cards[key];
    if (card && card.id === threadId && card.machine != null) return card;
  }
  return null;
}

// Resolves a thread id from a known source machine (child row / turn card); fails closed on ambiguity.
export function resolveThreadOpenKey<C extends { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  threadId: string,
  contextNodeId: string | null,
): { readonly key: string; readonly held: boolean; readonly ambiguous: boolean } {
  if (threadKeyParts(threadId) !== null) return { key: threadId, held: cards[threadId] !== undefined, ambiguous: false };
  const own = contextNodeId === null ? threadId : threadKey(threadId, { nodeId: contextNodeId });
  if (cards[own] !== undefined) return { key: own, held: true, ambiguous: false };
  // Remote machines only sync hot cards, so stay on `contextNodeId` rather than resolving to another machine's same-id card.
  if (contextNodeId !== null) return { key: own, held: false, ambiguous: false };
  let match: string | null = null;
  for (const key in cards) {
    const card = cards[key];
    if (!card || card.id !== threadId) continue;
    const cardKey = threadKey(card.id, card.machine);
    if (cardKey === own) continue;
    if (match !== null && match !== cardKey) return { key: own, held: false, ambiguous: true };
    match = cardKey;
  }
  if (match !== null) return { key: match, held: true, ambiguous: false };
  return { key: own, held: false, ambiguous: false };
}

// Resolves bare links on the source machine first, then the sole other machine holding the id (fails closed on ambiguity).
export function resolveThreadLinkKey<C extends { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  ids: readonly string[],
  contextNodeId: string | null,
): { readonly key: string; readonly held: boolean; readonly ambiguous: boolean } {
  for (const id of ids) {
    if (threadKeyParts(id) !== null) return { key: id, held: cards[id] !== undefined, ambiguous: false };
  }
  const sourceKey = (id: string) => (contextNodeId === null ? id : threadKey(id, { nodeId: contextNodeId }));
  for (const id of ids) {
    const key = sourceKey(id);
    if (cards[key] !== undefined) return { key, held: true, ambiguous: false };
  }
  const unheld = { key: sourceKey(ids[0] ?? ""), held: false, ambiguous: false } as const;
  for (const id of ids) {
    let match: string | null = null;
    for (const key in cards) {
      const card = cards[key];
      if (!card || card.id !== id) continue;
      const cardKey = threadKey(card.id, card.machine);
      if (match !== null && match !== cardKey) return { ...unheld, ambiguous: true };
      match = cardKey;
    }
    if (match !== null) return { key: match, held: true, ambiguous: false };
  }
  return unheld;
}

export function codexThreadLinkKey<C extends {
  readonly id: string;
  readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined;
  readonly engineRef?: Readonly<EngineRef> | null | undefined;
}>(cards: Readonly<Record<string, C | undefined>>, session: string, contextNodeId: string | null): string | null {
  const imported = resolveThreadLinkKey(cards, ["codex-" + session], contextNodeId);
  if (imported.held) return imported.key;
  if (imported.ambiguous) return null;
  let match: string | null = null;
  for (const key in cards) {
    const card = cards[key];
    if (card?.engineRef?.driver !== "codex" || card.engineRef.id !== session) continue;
    if (match !== null) return null;
    match = threadKey(card.id, card.machine);
  }
  return match;
}

export const THREAD_LINK_AMBIGUOUS = "More than one machine has a thread with this id";

export function threadKeyNodeId(key: string | null | undefined): string | null {
  return key ? (threadKeyParts(key)?.nodeId ?? null) : null;
}

export function machineForNode<C extends { readonly machine?: MachineRef | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  nodeId: string,
): MachineRef {
  for (const key in cards) {
    const machine = cards[key]?.machine;
    if (machine && machine.nodeId === nodeId) return machine;
  }
  return { nodeId, name: nodeId };
}

export function keyMachine<C extends { readonly machine?: MachineRef | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  key: string,
): MachineRef | null {
  const nodeId = threadKeyNodeId(key);
  return nodeId === null ? null : machineForNode(cards, nodeId);
}
