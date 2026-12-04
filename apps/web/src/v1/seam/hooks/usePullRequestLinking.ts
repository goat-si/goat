// Seam: replaces v1 apps/web/src/hooks/usePullRequestLinking.ts @916b5cc.
// Wires markdown PR link/unlink actions directly to GOAT 2's live `link_thread_pull_request`,
// `unlink_thread_pull_request`, and `thread_pull_request` host commands with deduped hydration
// and reactive per-thread multi-PR caching.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useSyncExternalStore } from "react";
import type { EnvironmentId, ScopedThreadRef } from "@goat/contracts";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import { create } from "zustand";
import type { HostClient } from "../../../host/client.ts";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import type { PullRequestRef, ThreadPullRequestStatus } from "../../../host/wire.ts";
import { findThreadCard } from "../../../host/threadIdentity.ts";
import { webT } from "../../../i18n/index.ts";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import { getForgePort } from "../goat2/forge/forgePort.ts";
import { holdThreadPrDiscovery, releaseThreadPrDiscovery } from "../goat2/forge/threadPrDiscoveryHold.ts";
import { useTimelineThreadId } from "../goat2/timeline/threadContext.ts";

interface LinkedPullRequestsStoreState {
  readonly byThreadId: Readonly<Record<string, ReadonlyArray<PullRequestRef>>>;
  setThreadPullRequests: (threadId: string, refs: ReadonlyArray<PullRequestRef>) => void;
  resetForTests: () => void;
}

const useLinkedPullRequestsStore = create<LinkedPullRequestsStoreState>((set) => ({
  byThreadId: {},
  setThreadPullRequests: (threadId, refs) =>
    set((state) => ({
      byThreadId: {
        ...state.byThreadId,
        [threadId]: refs,
      },
    })),
  resetForTests: () => set({ byThreadId: {} }),
}));

interface ClientHydrationTracker {
  readonly hydrated: Set<string>;
  readonly inFlight: Set<string>;
  readonly mutated: Set<string>;
}

let clientHydrationTrackers = new WeakMap<HostClient, ClientHydrationTracker>();

function trackerForClient(client: HostClient): ClientHydrationTracker {
  let tracker = clientHydrationTrackers.get(client);
  if (!tracker) {
    tracker = {
      hydrated: new Set<string>(),
      inFlight: new Set<string>(),
      mutated: new Set<string>(),
    };
    clientHydrationTrackers.set(client, tracker);
  }
  return tracker;
}

const NO_SUBSCRIBE = () => () => {};
const READ_FALSE = (): boolean => false;

function samePullRequestRef(a: PullRequestRef, b: PullRequestRef): boolean {
  return (
    a.host.toLowerCase() === b.host.toLowerCase() &&
    a.repository.toLowerCase() === b.repository.toLowerCase() &&
    a.number === b.number
  );
}

function refsFromStatus(status: ThreadPullRequestStatus): ReadonlyArray<PullRequestRef> {
  if (Array.isArray(status.pullRequests)) {
    return status.pullRequests.map((entry) => ({
      host: entry.host,
      repository: entry.repository,
      number: entry.number,
    }));
  }
  if (status.pullRequest) {
    return [
      {
        host: status.pullRequest.host,
        repository: status.pullRequest.repository,
        number: status.pullRequest.number,
      },
    ];
  }
  return [];
}

function readThreadShellId(thread: unknown): string | null {
  if (typeof thread !== "object" || thread === null) return null;
  const candidate = (thread as { readonly id?: unknown }).id;
  return typeof candidate === "string" && candidate.length > 0 ? candidate : null;
}

function readThreadShellPullRequests(thread: unknown): ReadonlyArray<PullRequestRef> {
  if (typeof thread !== "object" || thread === null) return [];
  const raw = (thread as { readonly pullRequests?: unknown }).pullRequests;
  if (!Array.isArray(raw)) return [];
  const refs: PullRequestRef[] = [];
  for (const item of raw) {
    if (typeof item !== "object" || item === null) continue;
    const candidate = item as {
      readonly host?: unknown;
      readonly repository?: unknown;
      readonly number?: unknown;
    };
    if (
      typeof candidate.host === "string" &&
      typeof candidate.repository === "string" &&
      typeof candidate.number === "number"
    ) {
      refs.push({
        host: candidate.host,
        repository: candidate.repository,
        number: candidate.number,
      });
    }
  }
  return refs;
}

function hydrateThreadPullRequests(client: HostClient, threadId: string): void {
  if (client.getSnapshot().connection !== "open") return;
  const tracker = trackerForClient(client);
  if (tracker.hydrated.has(threadId) || tracker.inFlight.has(threadId)) return;
  tracker.inFlight.add(threadId);
  void client
    .threadPullRequest({ threadId, refresh: false })
    .then(
      (response) => {
        tracker.hydrated.add(threadId);
        if (tracker.mutated.has(threadId)) return;
        if (response.ok && response.value?.threadPullRequest) {
          syncThreadPullRequests(threadId, response.value.threadPullRequest);
        }
      },
      () => {
        tracker.hydrated.add(threadId);
      },
    )
    .finally(() => {
      tracker.inFlight.delete(threadId);
    });
}

/** Updates the reactive linked-PR cache from a host `ThreadPullRequestStatus` response. */
export function syncThreadPullRequests(
  threadId: string,
  status: ThreadPullRequestStatus,
): void {
  useLinkedPullRequestsStore.getState().setThreadPullRequests(threadId, refsFromStatus(status));
}

/** Clears cached linked PRs and per-client hydration state (for unit tests). */
export function resetLinkedPullRequestsForTests(): void {
  useLinkedPullRequestsStore.getState().resetForTests();
  clientHydrationTrackers = new WeakMap<HostClient, ClientHydrationTracker>();
}

export const resetPullRequestLinkingForTests = resetLinkedPullRequestsForTests;

export function usePullRequestLinking(_environmentId: EnvironmentId | null | undefined) {
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const connected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );
  const byThreadId = useLinkedPullRequestsStore((state) => state.byThreadId);

  // ratchet-allow react-effect-hooks -- hydrates host-linked pull requests once per connected timeline thread
  useEffect(() => {
    if (client === null || !connected || !timelineThreadId) return;
    hydrateThreadPullRequests(client, timelineThreadId);
  }, [client, connected, timelineThreadId]);

  return {
    canLink: (href: string): boolean => {
      if (client === null || !connected) return false;
      return sourceControlClients.parseChangeRequestUrl(href)?.link !== undefined;
    },
    isLinked: (thread: unknown, href: string): boolean => {
      const parsed = sourceControlClients.parseChangeRequestUrl(href)?.link;
      if (!parsed) return false;
      const target: PullRequestRef = {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
      };
      const threadId = readThreadShellId(thread);
      if (threadId !== null) {
        if (client !== null && connected) {
          const tracker = trackerForClient(client);
          if (!tracker.hydrated.has(threadId) && !tracker.inFlight.has(threadId)) {
            queueMicrotask(() => hydrateThreadPullRequests(client, threadId));
          }
        }
        if (Object.hasOwn(byThreadId, threadId)) {
          return (byThreadId[threadId] ?? []).some((entry) => samePullRequestRef(entry, target));
        }
      }
      return readThreadShellPullRequests(thread).some((entry) => samePullRequestRef(entry, target));
    },
    changeLink: async (
      threadRef: ScopedThreadRef,
      href: string,
      linked: boolean,
    ): Promise<boolean> => {
      const parsed = sourceControlClients.parseChangeRequestUrl(href)?.link;
      if (!parsed) return false;
      const failureTitle = linked
        ? webT("prLink.linkFailedTitle")
        : webT("prLink.unlinkFailedTitle");
      if (client === null || client.getSnapshot().connection !== "open") {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: failureTitle,
            description: webT("prLink.notConnected"),
          }),
        );
        return false;
      }
      const pullRequest: PullRequestRef = {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
      };
      const safeUrl = (() => {
        const trimmed = href.trim();
        try {
          const parsedUrl = new URL(trimmed);
          if (parsedUrl.protocol !== "https:") return undefined;
          if (parsedUrl.username || parsedUrl.password) return undefined;
          if (parsedUrl.port && parsedUrl.port !== "443") return undefined;
          if (parsedUrl.hostname.toLowerCase() !== pullRequest.host.toLowerCase()) return undefined;
          return trimmed;
        } catch {
          return undefined;
        }
      })();
      const tracker = trackerForClient(client);
      tracker.mutated.add(threadRef.threadId);
      const result = linked
        ? await client.linkThreadPullRequest({
            threadId: threadRef.threadId,
            pullRequest,
            ...(safeUrl ? { url: safeUrl } : {}),
          })
        : await client.unlinkThreadPullRequest({
            threadId: threadRef.threadId,
            pullRequest,
          });
      if (!result.ok) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: failureTitle,
            description: result.error?.message ?? "An error occurred.",
          }),
        );
        return false;
      }
      tracker.hydrated.add(threadRef.threadId);
      // Modern local hosts with host_status.threadPrTracking persist unlink tombstones, so fresh
      // local unlinks need no local hold. Older hosts and remote threads (whose owning machine's
      // tombstone capability is not advertised on the forwarding host) retain the local hold;
      // pre-upgrade holds are preserved until explicitly cleared by a link.
      const forgePort = getForgePort(client);
      const cards = typeof client.getSnapshot === "function" ? client.getSnapshot().state.cards : undefined;
      const isRemoteThread =
        threadRef.environmentId !== GOAT2_ENVIRONMENT_ID ||
        (cards !== undefined && findThreadCard(cards, threadRef.threadId)?.machine != null);
      if (linked) {
        releaseThreadPrDiscovery(threadRef.threadId);
      } else if (isRemoteThread || forgePort.supportsThreadPrTracking?.() !== true) {
        holdThreadPrDiscovery(threadRef.threadId);
      }
      forgePort.invalidateThreadPullRequest?.({ threadId: threadRef.threadId });
      const status = result.value?.threadPullRequest;
      if (status) {
        syncThreadPullRequests(threadRef.threadId, status);
        return true;
      }
      const current = useLinkedPullRequestsStore.getState().byThreadId[threadRef.threadId] ?? [];
      const next = linked
        ? current.some((entry) => samePullRequestRef(entry, pullRequest))
          ? current
          : [...current, pullRequest]
        : current.filter((entry) => !samePullRequestRef(entry, pullRequest));
      useLinkedPullRequestsStore.getState().setThreadPullRequests(threadRef.threadId, next);
      return true;
    },
  };
}
