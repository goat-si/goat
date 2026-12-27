import { useSyncExternalStore } from "react";
import type { GitStatusResult } from "@goat2/contracts-rs";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import type { HostClient } from "../host/client.ts";
import type { WorkspaceFileScope } from "@goat2/client";
import { findThreadCard, threadKeyParts } from "../host/threadIdentity.ts";

export const WORKSPACE_MUTATION_DEBOUNCE_MS = 250;

type MutationListener = () => void;
type SubscribeFn = (onStoreChange: MutationListener) => () => void;

interface ClientWorkspaceWatchEntry {
  refCount: number;
  timer: ReturnType<typeof setTimeout> | null;
  readonly close: () => void;
}

interface LiveGitStatusEntry {
  readonly revision: number;
  readonly mutationRev: number;
  readonly status: GitStatusResult;
  readonly includesBranchChanges: boolean;
}

const mutationRevisions = new Map<string, number>();
const mutationListeners = new Map<string, Set<MutationListener>>();
const clientWatches = new WeakMap<HostClient, Map<string, ClientWorkspaceWatchEntry>>();
const clientLiveGitStatus = new WeakMap<HostClient, Map<string, LiveGitStatusEntry>>();
const clientSubscribeCache = new WeakMap<HostClient, Map<string, SubscribeFn>>();
const localSubscribeCache = new Map<string, SubscribeFn>();
const noopMutationSubscribe: SubscribeFn = () => () => {};

export function normalizeWorkspaceKey(cwd: string, machineNodeId?: string | null): string {
  const normalized = cwd.length > 1 ? cwd.replace(/\/+$/, "") : cwd;
  return machineNodeId ? `remote:${machineNodeId}:${normalized}` : normalized;
}

export function resolveScopeMachineNodeId(
  client: HostClient | null | undefined,
  scope?: string | WorkspaceFileScope | null,
): { readonly scopeObj?: WorkspaceFileScope; readonly machineNodeId?: string } {
  if (!scope) return {};
  const scopeObj: WorkspaceFileScope = typeof scope === "string" ? { threadId: scope } : scope;
  if (scopeObj.machine?.nodeId) {
    return { scopeObj, machineNodeId: scopeObj.machine.nodeId };
  }
  const threadId = scopeObj.threadId;
  if (!threadId) return { scopeObj };
  const parts = threadKeyParts(threadId);
  if (parts) return { scopeObj, machineNodeId: parts.nodeId };
  if (client && typeof client.getSnapshot === "function") {
    const card = findThreadCard(client.getSnapshot().state.cards, threadId);
    if (card?.machine?.nodeId) {
      return { scopeObj: { threadId, machine: card.machine }, machineNodeId: card.machine.nodeId };
    }
  }
  return { scopeObj };
}

const NO_HOST_SUBSCRIBE = () => () => {};

/** The machine a thread's workspace is on, from the host snapshot: subscribed, so it follows the thread's card. */
export function useScopeMachine(client: HostClient | null, threadId: string | null) {
  const scopeMachine = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_HOST_SUBSCRIBE,
    () => client && threadId ? findThreadCard(client.getSnapshot().state.cards, threadId)?.machine : undefined,
    () => undefined,
  );
  const remoteNodeId = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_HOST_SUBSCRIBE,
    () => resolveScopeMachineNodeId(client, threadId).machineNodeId,
    () => undefined,
  );
  return { scopeMachine, remoteNodeId };
}

/** Current monotonic workspace mutation revision for `cwd` (0 before any save, git action, or workspace_changed). */
export function getWorkspaceMutationRevision(
  cwd: string | null | undefined,
  machineNodeId?: string | null,
): number {
  if (!cwd) return 0;
  return mutationRevisions.get(normalizeWorkspaceKey(cwd, machineNodeId)) ?? 0;
}

/** Bumps the workspace mutation revision for `cwd` and notifies Changes/Git subscribers. */
export function notifyWorkspaceMutation(
  cwd: string | null | undefined,
  machineNodeId?: string | null,
): number {
  if (!cwd) return 0;
  const key = normalizeWorkspaceKey(cwd, machineNodeId);
  const next = (mutationRevisions.get(key) ?? 0) + 1;
  mutationRevisions.set(key, next);
  const listeners = mutationListeners.get(key);
  if (listeners) {
    for (const listener of [...listeners]) listener();
  }
  return next;
}

/** Returns the latest live-pushed Git status for `(cwd, machineNodeId)` if it matches the current mutation revision. */
export function getCachedLiveGitStatus(
  client: HostClient | null | undefined,
  cwd: string,
  machineNodeId?: string | null,
  requireBranchChanges = false,
): GitStatusResult | null {
  if (!client) return null;
  const key = normalizeWorkspaceKey(cwd, machineNodeId);
  const cached = clientLiveGitStatus.get(client)?.get(key);
  if (!cached) return null;
  if (requireBranchChanges && !cached.includesBranchChanges) return null;
  if (cached.mutationRev !== getWorkspaceMutationRevision(cwd, machineNodeId)) return null;
  return cached.status;
}

function setCachedLiveGitStatus(
  client: HostClient,
  key: string,
  entry: LiveGitStatusEntry,
): void {
  let byKey = clientLiveGitStatus.get(client);
  if (byKey === undefined) {
    byKey = new Map();
    clientLiveGitStatus.set(client, byKey);
  }
  byKey.set(key, entry);
}

export function clearCachedLiveGitStatus(client: HostClient, key: string): void {
  clientLiveGitStatus.get(client)?.delete(key);
}

function retainClientWatch(
  client: HostClient,
  cwd: string,
  scope?: WorkspaceFileScope,
  machineNodeId?: string,
): () => void {
  const key = normalizeWorkspaceKey(cwd, machineNodeId);
  let byKey = clientWatches.get(client);
  if (byKey === undefined) {
    byKey = new Map();
    clientWatches.set(client, byKey);
  }
  let entry = byKey.get(key);
  if (entry === undefined) {
    const scheduleBump = () => {
      if (!entry || entry.timer !== null) return;
      entry.timer = setTimeout(() => {
        if (!entry) return;
        entry.timer = null;
        notifyWorkspaceMutation(cwd, machineNodeId);
      }, WORKSPACE_MUTATION_DEBOUNCE_MS);
    };
    let fallbackWatch: { close(): void } | null = null;
    let vcsUnsub: (() => void) | null = null;
    let lastVcsRevision: number | null = null;
    let closed = false;

    const ensureFallbackWatch = () => {
      if (closed || fallbackWatch !== null) return;
      fallbackWatch =
        typeof client.watchWorkspace === "function"
          ? client.watchWorkspace(
              cwd,
              [""],
              (frame) => {
                if (frame.type === "workspace_changed") scheduleBump();
              },
              scope,
            )
          : null;
    };
    const closeFallbackWatch = () => {
      fallbackWatch?.close();
      fallbackWatch = null;
    };
    const closeVcsSub = () => {
      vcsUnsub?.();
      vcsUnsub = null;
      lastVcsRevision = null;
      clearCachedLiveGitStatus(client, key);
    };
    const startVcsSub = () => {
      if (closed || vcsUnsub !== null || typeof client.subscribeVcsStatus !== "function") return;
      closeFallbackWatch();
      vcsUnsub = client.subscribeVcsStatus(
        {
          cwd,
          includePr: false,
          includeBranchChanges: true,
          ...(scope?.threadId !== undefined ? { threadId: scope.threadId } : {}),
          ...(scope?.machine !== undefined ? { machine: scope.machine } : {}),
        },
        (update) => {
          if (closed) return;
          const isInitial = lastVcsRevision === null;
          const advanced = lastVcsRevision !== null && update.revision > lastVcsRevision;
          const isLiveUpdate = advanced || (isInitial && update.updateKind !== undefined && update.updateKind !== "snapshot");
          lastVcsRevision = Math.max(lastVcsRevision ?? 0, update.revision);
          if (isLiveUpdate) {
            if (entry && entry.timer !== null) {
              clearTimeout(entry.timer);
              entry.timer = null;
            }
            // Store before notifying so subscribers reading `getCachedLiveGitStatus` inside their
            // synchronous callback or follow-up `getGitStatus` immediately see the live snapshot.
            const nextMutRev = getWorkspaceMutationRevision(cwd, machineNodeId) + 1;
            setCachedLiveGitStatus(client, key, {
              revision: update.revision,
              mutationRev: nextMutRev,
              status: update.status,
              includesBranchChanges: true,
            });
            notifyWorkspaceMutation(cwd, machineNodeId);
          } else {
            setCachedLiveGitStatus(client, key, {
              revision: update.revision,
              mutationRev: getWorkspaceMutationRevision(cwd, machineNodeId),
              status: update.status,
              includesBranchChanges: true,
            });
          }
        },
        (err) => {
          if (closed) return;
          // Fall back cleanly to legacy root watch on older peers/hosts.
          if (err.code === "remote_outdated" || err.code === "not_available" || err.code === "bad_frame") {
            closeVcsSub();
            ensureFallbackWatch();
          }
        },
      );
    };

    let stopCap: (() => void) | null = null;
    if (
      typeof client.watchVcsLiveStatusCapability === "function" &&
      typeof client.subscribeVcsStatus === "function"
    ) {
      stopCap = client.watchVcsLiveStatusCapability((liveEnabled) => {
        if (closed) return;
        if (liveEnabled === true) {
          startVcsSub();
        } else {
          closeVcsSub();
          ensureFallbackWatch();
        }
      });
    } else {
      ensureFallbackWatch();
    }

    const stopAny =
      typeof client.onWorkspaceChanged === "function"
        ? client.onWorkspaceChanged((changedCwd, changedScope) => {
            if (normalizeWorkspaceKey(changedCwd, changedScope?.machine?.nodeId) === key) scheduleBump();
          })
        : null;
    entry = {
      refCount: 0,
      timer: null,
      close: () => {
        closed = true;
        if (entry && entry.timer !== null) {
          clearTimeout(entry.timer);
          entry.timer = null;
        }
        stopCap?.();
        stopAny?.();
        closeVcsSub();
        closeFallbackWatch();
      },
    };
    byKey.set(key, entry);
  }
  entry.refCount += 1;
  const active = entry;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    active.refCount -= 1;
    if (active.refCount <= 0) {
      active.close();
      if (byKey.get(key) === active) byKey.delete(key);
    }
  };
}

/** Subscribes to workspace mutations for `cwd` (saves, git actions, and debounced `workspace_changed` when `client` is given). */
export function subscribeWorkspaceMutation(
  cwd: string,
  listener: MutationListener,
  client?: HostClient | null,
  scope?: string | WorkspaceFileScope | null,
): () => void {
  const { scopeObj, machineNodeId } = resolveScopeMachineNodeId(client, scope);
  const key = normalizeWorkspaceKey(cwd, machineNodeId);
  let listeners = mutationListeners.get(key);
  if (listeners === undefined) {
    listeners = new Set();
    mutationListeners.set(key, listeners);
  }
  listeners.add(listener);
  const releaseWatch = client ? retainClientWatch(client, cwd, scopeObj, machineNodeId) : null;
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && mutationListeners.get(key) === listeners) {
      mutationListeners.delete(key);
    }
    releaseWatch?.();
  };
}

function stableMutationSubscriber(
  client: HostClient | null,
  cwd: string | null,
  scope?: string | WorkspaceFileScope | null,
): SubscribeFn {
  if (!cwd) return noopMutationSubscribe;
  const { scopeObj, machineNodeId } = resolveScopeMachineNodeId(client, scope);
  const key = `${normalizeWorkspaceKey(cwd, machineNodeId)}\0${scopeObj?.threadId ?? ""}`;
  if (client === null) {
    const existing = localSubscribeCache.get(key);
    if (existing !== undefined) return existing;
    const sub: SubscribeFn = (listener) => subscribeWorkspaceMutation(cwd, listener, null, scopeObj);
    localSubscribeCache.set(key, sub);
    return sub;
  }
  let byKey = clientSubscribeCache.get(client);
  if (byKey === undefined) {
    byKey = new Map();
    clientSubscribeCache.set(client, byKey);
  }
  const existing = byKey.get(key);
  if (existing !== undefined) return existing;
  const sub: SubscribeFn = (listener) => subscribeWorkspaceMutation(cwd, listener, client, scopeObj);
  byKey.set(key, sub);
  return sub;
}

/** Reactive workspace mutation counter for `cwd`: bumps on Files tab saves, git actions, and debounced `workspace_changed`. */
export function useWorkspaceMutationRevision(
  client: HostClient | null,
  cwd: string | null,
  scope?: string | WorkspaceFileScope | null,
): number {
  const { machineNodeId } = resolveScopeMachineNodeId(client, scope);
  return useSyncExternalStore(
    stableMutationSubscriber(client, cwd, scope),
    () => getWorkspaceMutationRevision(cwd, machineNodeId),
    () => 0,
  );
}
