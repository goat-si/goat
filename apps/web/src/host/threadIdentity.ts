import type { MachineRef } from "@goat2/contracts-rs";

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

/**
 * The card for a thread id that may be a raw remote id (surfaces such as the timeline and Changes get card.id): the
 * store keys remote cards by machine (threadKey), so a miss on the raw id falls back to the remote card with that id.
 * A remote thread must never be mistaken for a local one (rollback and diffs would hit this host).
 */
export const LOCAL_HOST_ENVIRONMENT_ID = "goat2-local";

export function collectKnownRemoteNodeIds<C extends { readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
): ReadonlySet<string> {
  const nodes = new Set<string>();
  for (const key in cards) {
    const nodeId = cards[key]?.machine?.nodeId;
    if (nodeId) nodes.add(nodeId);
  }
  return nodes;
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

/**
 * Resolves the `cards` owner key for a card's launcher (`launchedBy` / `delegatedFrom`), matching:
 * - same machine (`environmentId` null/empty) -> child's machine
 * - local machine (`environmentId === "goat2-local"` or an ID not present in remote cards) -> raw threadId
 * - remote peer (`environmentId` matches a known remote card nodeId) -> `threadKey(threadId, { nodeId })`
 */
export function resolveLauncherOwnerKey<C extends { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }>(
  child: Pick<C, "machine">,
  ref: { readonly threadId: string; readonly environmentId?: string | null | undefined },
  cards: Readonly<Record<string, C | undefined>>,
  knownRemoteNodes?: ReadonlySet<string> | undefined,
): string {
  const rawEnvId = ref.environmentId?.trim() || null;
  if (!rawEnvId) return threadKey(ref.threadId, child.machine);
  if (rawEnvId === LOCAL_HOST_ENVIRONMENT_ID) return ref.threadId;
  const remotes = knownRemoteNodes ?? collectKnownRemoteNodeIds(cards);
  const remoteKey = threadKey(ref.threadId, { nodeId: rawEnvId });
  if (remotes.has(rawEnvId) || cards[remoteKey]) return remoteKey;
  return ref.threadId;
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
    readonly knownRemoteNodes?: ReadonlySet<string> | undefined;
    readonly matchMode?: "direct_or_delegated" | "launched_non_delegated" | "any";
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
  if (scope.nodeId !== null) {
    return rawEnvId === null
      ? (candidate.machine?.nodeId ?? null) === scope.nodeId
      : rawEnvId === scope.nodeId;
  }
  if (rawEnvId === null) return candidate.machine == null;
  if (rawEnvId === LOCAL_HOST_ENVIRONMENT_ID) return true;
  const remotes = options?.knownRemoteNodes ?? collectKnownRemoteNodeIds(cards);
  const remoteCandidateKey = threadKey(scope.rawId, { nodeId: rawEnvId });
  if (remotes.has(rawEnvId) || cards[remoteCandidateKey] !== undefined) return false;
  return true;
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

/**
 * The store key a thread id opens as, seen from the thread (or machine) it was opened from: a link in a message, a
 * child row in an agents panel, a turn's card. GOAT 1 resolves a link on the source's own environment first, then on
 * the one other environment holding that id, and names none when two do (v1 packages/shared/src/threadLinks.ts:171-192
 * resolveThreadLinkRef; MarkdownThreadLink.tsx:20-41 opens the matched thread's environment). GOAT 2 holds a remote
 * machine's cards only while it is linked (and only its hot cards), so from a thread on another machine an id always
 * resolves on that machine: a thread there starts its children and reports its tasks there (owner bug 2026-12-04,
 * depth 2+). From this machine, a held local card wins, else the one other machine holding the id.
 * A scoped key passes through. `contextNodeId` null: the source is this machine.
 *
 * Returns the key and whether a held card backs it; `ambiguous` when two other machines hold the id (fail closed).
 */
export function resolveThreadOpenKey<C extends { readonly id: string; readonly machine?: Pick<MachineRef, "nodeId"> | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  threadId: string,
  contextNodeId: string | null,
): { readonly key: string; readonly held: boolean; readonly ambiguous: boolean } {
  if (threadKeyParts(threadId) !== null) return { key: threadId, held: cards[threadId] !== undefined, ambiguous: false };
  const own = contextNodeId === null ? threadId : threadKey(threadId, { nodeId: contextNodeId });
  if (cards[own] !== undefined) return { key: own, held: true, ambiguous: false };
  // From a thread on another machine the id stays on that machine even before its card arrives: this app holds only
  // part of that machine's cards, so a same-id card elsewhere is never proof the thread is not there (fail closed).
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

/**
 * Where a bare `goat-thread://v1/<id>` link in a message opens (audit P1-2: a link inside a thread on machine A to a
 * thread machine B runs opened A:<id> and waited forever). Unlike a child row or a turn's card, which know the thread
 * runs on the source machine (resolveThreadOpenKey), an agent may write any thread's id in a link. GOAT 1
 * (packages/v1/shared/src/threadLinks.ts:171-192 resolveThreadLinkRef) and the phone
 * (apps/mobile/src/lib/mobileThreadLinks.ts resolveMobileThreadLink) resolve it:
 * 1. on the source's machine (`contextNodeId`, null for this machine);
 * 2. on the one other machine holding the id, this machine included; two or more are ambiguous (GOAT 1 fails closed
 *    where the phone prefers this machine: two machines sharing an id never open the wrong one).
 * Each step tries every written form of the id (`ids`: as written, then percent-decoded) before the next step.
 * Unheld (the source machine's key) when no held card names it: the caller asks the host (locate_thread), since this
 * app holds only part of a linked machine's cards. A scoped key passes through.
 */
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

/** Shown when two other machines hold the id a link or child row names: neither opens. */
export const THREAD_LINK_AMBIGUOUS = "More than one machine has a thread with this id";

/** The machine node id a store key names (null: this machine). */
export function threadKeyNodeId(key: string | null | undefined): string | null {
  return key ? (threadKeyParts(key)?.nodeId ?? null) : null;
}

/** The machine a node id names, with the name a held card of that machine gives it (else the node id). */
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

/** The machine a machine-scoped store key names (null for a key of this machine). */
export function keyMachine<C extends { readonly machine?: MachineRef | null | undefined }>(
  cards: Readonly<Record<string, C | undefined>>,
  key: string,
): MachineRef | null {
  const nodeId = threadKeyNodeId(key);
  return nodeId === null ? null : machineForNode(cards, nodeId);
}
