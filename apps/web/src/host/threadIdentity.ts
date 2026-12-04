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
