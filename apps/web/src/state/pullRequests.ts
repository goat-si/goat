import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { trimOldest } from "../lib/boundedMap.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
// Seam (lane F, wp8 / thread sidebar; wired to GOAT 2 Forge): replaces v1 apps/web/src/state/pullRequests.ts @916b5cc.
// Bridges linkedPullRequestDetailAtom, useSharedPullRequestSummary, and pullRequestEnvironment.detail to live HostClient / ForgePort
// (`pull_request_get` and `subscribe_pull_request`) with clean degradation when forge is unavailable or disconnected.
// C-3b: open reads also follow the host's pull request refresh epochs (`subscribe_pull_request_refreshes`, HostClient
// watchPullRequestRefreshes): each moved revision reads them again, as v1 client-runtime prMethods.ts hostRefreshes did.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import {
  ProjectId,
  SourceControlProviderKind,
  type EnvironmentId,
  type PullRequestCheck,
  type PullRequestDetail,
  type PullRequestSummary,
} from "@goat2/contracts";
import {
  normalizePullRequestCheckStatus,
  normalizePullRequestChecksState,
  normalizePullRequestMergeability,
  normalizePullRequestReviewDecision,
  normalizePullRequestState,
  readOnlyPullRequestCapabilities,
  readOnlyPullRequestViewerPermissions,
} from "@goat2/client";
import type {
  PullRequestDetail as WirePullRequestDetail,
  PullRequestRef as WirePullRequestRef,
  PullRequestSummary as WirePullRequestSummary,
  ThreadPullRequestStatus as WireThreadPullRequestStatus,
} from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { appAtomRegistry } from "../rpc/atomRegistry";
import {
  getForgePort,
  pullRequestKey,
  resolveThreadPullRequests,
  summaryToRef,
  useEnabledForgePort,
  type ForgePort,
} from "../forge/forgePort";
import { watchPullRequestRefreshRevision } from "../forge/pullRequestRefreshRevision";
import { GOAT2_SCRATCH_ROOT, listedProjects, newThreadProject, readNewThreadDraft } from "../newThreadDraft";
import { currentPalettePort } from "../palette/palettePort";
import { timelineHostAtom } from "../timeline/hostItems";
import { webT } from "../i18n/index.ts";

const PULL_REQUEST_IDLE_TTL_MS = 5_000;
const DEFAULT_FORGE_HOST = "github.com";

type SubscribeFn = (onStoreChange: () => void) => () => void;

const refreshRevisionStores = new WeakMap<HostClient, { readonly subscribe: SubscribeFn; readonly read: () => number }>();
const noRefreshRevision = { subscribe: (() => () => {}) as SubscribeFn, read: () => 0 };

/**
 * A token that moves each time the host's pull request data may have changed (refresh epoch moved), for views that
 * read pull request derived data some other way (the Changes tab's `pr` scope list). 0 while `enabled` is false.
 */
export function usePullRequestRefreshRevision(client: HostClient | null, enabled = true): number {
  let store = noRefreshRevision;
  if (enabled && client !== null) {
    const existing = refreshRevisionStores.get(client);
    if (existing !== undefined) store = existing;
    else {
      let moves = 0;
      store = {
        subscribe: (onStoreChange) =>
          watchPullRequestRefreshRevision(client, () => {
            moves += 1;
            onStoreChange();
          }),
        read: () => moves,
      };
      refreshRevisionStores.set(client, store);
    }
  }
  return useSyncExternalStore(store.subscribe, store.read, () => 0);
}

// P3-W (lifted RightPanelTab.tsx, a pull request tab's state icon): v1 state/pullRequests.ts:57-73 verbatim.
function compareSummaries(current: PullRequestSummary, incoming: PullRequestSummary): number {
  const merged = Number(incoming.state === "merged") - Number(current.state === "merged");
  if (merged !== 0) return merged;
  const updated = Date.parse(incoming.updatedAt) - Date.parse(current.updatedAt);
  if (updated !== 0) return updated;
  if (current.observedAt === undefined && incoming.observedAt === undefined) return 0;
  return (incoming.observedAt ?? -Infinity) - (current.observedAt ?? -Infinity);
}

export function newestPullRequestSummary(
  current: PullRequestSummary | null,
  observed: PullRequestSummary | null,
): PullRequestSummary | null {
  if (current === null) return observed;
  if (observed === null) return current;
  return compareSummaries(current, observed) >= 0 ? observed : current;
}

interface NormalizedPullRequestInput {
  readonly projectId: ProjectId;
  readonly host: string;
  readonly repository: string;
  readonly number: number;
  readonly cwd: string | null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

export function normalizePullRequestInput(input: unknown): NormalizedPullRequestInput | null {
  if (!isRecord(input)) return null;
  const rawRepository = typeof input.repository === "string" ? input.repository.trim() : "";
  const rawNumber = input.number;
  if (
    rawRepository.length === 0 ||
    typeof rawNumber !== "number" ||
    !Number.isSafeInteger(rawNumber) ||
    rawNumber < 1
  ) {
    return null;
  }
  const projectId =
    typeof input.projectId === "string" && input.projectId.trim().length > 0
      ? ProjectId.make(input.projectId.trim())
      : ProjectId.make("forge");
  let host =
    typeof input.host === "string" && input.host.trim().length > 0
      ? input.host.trim().toLowerCase()
      : null;
  if (host === null && typeof input.url === "string" && input.url.trim().length > 0) {
    const parsed = sourceControlClients.parseChangeRequestUrl(input.url)?.link;
    if (parsed !== undefined) {
      host = (parsed.authority ?? parsed.host).toLowerCase();
    }
  }
  if (host === null) {
    const project = listedProjects().find((entry) => entry.id === projectId);
    const keyHost = project?.repositoryIdentity?.canonicalKey.split("/")[0]?.trim();
    if (keyHost && keyHost.length > 0) host = keyHost.toLowerCase();
  }
  const explicitCwd =
    typeof input.cwd === "string" && input.cwd.trim().length > 0 ? input.cwd.trim() : null;
  return {
    projectId,
    host: host ?? DEFAULT_FORGE_HOST,
    repository: rawRepository,
    number: rawNumber,
    cwd: explicitCwd,
  };
}

export function resolveForgeCwd(
  input: NormalizedPullRequestInput,
  client: HostClient | null,
): string | null {
  if (input.cwd !== null) return input.cwd;
  const projects = listedProjects();
  const palettePort = currentPalettePort();
  const cards = client?.getSnapshot().state.cards;
  const activeCard = palettePort?.activeThreadId ? cards?.[palettePort.activeThreadId] : undefined;
  if (activeCard && (activeCard.projectId === input.projectId || input.projectId === "forge")) {
    const cwd = effectiveThreadCwd(activeCard);
    if (cwd) return cwd;
  }
  const matched = projects.find((entry) => entry.id === input.projectId);
  if (matched && matched.workspaceRoot !== GOAT2_SCRATCH_ROOT && matched.workspaceRoot.trim().length > 0) {
    return matched.workspaceRoot;
  }
  if (palettePort?.cwd && palettePort.cwd.trim().length > 0) {
    return palettePort.cwd;
  }
  if (cards && palettePort?.activeThreadId && !activeCard?.projectId) {
    const activeCwd = effectiveThreadCwd(cards[palettePort.activeThreadId]);
    if (activeCwd && activeCwd.trim().length > 0) return activeCwd;
  }
  const currentProject = newThreadProject();
  if (!readNewThreadDraft().machine && currentProject.workspaceRoot !== GOAT2_SCRATCH_ROOT && currentProject.workspaceRoot.trim().length > 0) {
    return currentProject.workspaceRoot;
  }
  const firstProject = projects.find(
    (entry) => entry.workspaceRoot !== GOAT2_SCRATCH_ROOT && entry.workspaceRoot.trim().length > 0,
  );
  if (firstProject) return firstProject.workspaceRoot;
  if (cards) {
    for (const card of Object.values(cards)) {
      const cardCwd = effectiveThreadCwd(card);
      if (cardCwd && cardCwd.trim().length > 0) return cardCwd;
    }
  }
  return null;
}

function inferProviderKind(host: string, url: string): SourceControlProviderKind {
  const fromUrl = sourceControlClients.findByChangeRequestUrl(url)?.kind;
  if (fromUrl !== undefined) return fromUrl;
  const fromHost = sourceControlClients.findByPublicHost(host)?.kind;
  if (fromHost !== undefined) return fromHost;
  return SourceControlProviderKind.make("github");
}

function toV1PullRequestSummary(
  wire: WirePullRequestSummary,
  projectId: ProjectId,
): PullRequestSummary {
  const syncedMs = Date.parse(wire.syncedAt);
  const reviewDecision = normalizePullRequestReviewDecision(wire.reviewDecision);
  const checksState = normalizePullRequestChecksState(wire.checksState);
  return {
    provider: inferProviderKind(wire.host, wire.url),
    projectId,
    repository: wire.repository,
    number: wire.number,
    title: wire.title,
    url: wire.url,
    state: normalizePullRequestState(wire.state),
    isDraft: wire.isDraft,
    headBranch: wire.headBranch,
    baseBranch: wire.baseBranch,
    updatedAt: wire.updatedAt ?? wire.syncedAt,
    observedAt: Number.isFinite(syncedMs) ? syncedMs : Date.now(),
    ...(wire.author === undefined ? {} : { author: wire.author }),
    ...(wire.additions === undefined ? {} : { additions: wire.additions }),
    ...(wire.deletions === undefined ? {} : { deletions: wire.deletions }),
    ...(wire.changedFiles === undefined ? {} : { changedFiles: wire.changedFiles }),
    ...(reviewDecision === undefined ? {} : { reviewDecision }),
    ...(checksState === undefined ? {} : { checksState }),
    ...(wire.mergeability === undefined ? {} : { mergeability: normalizePullRequestMergeability(wire.mergeability) }),
    ...(wire.rebaseRequired === undefined ? {} : { rebaseRequired: wire.rebaseRequired }),
  };
}

function toV1PullRequestDetail(
  summary: WirePullRequestSummary,
  detail: WirePullRequestDetail | undefined,
  projectId: ProjectId,
  cwd: string,
): PullRequestDetail {
  const v1Summary = toV1PullRequestSummary(summary, projectId);
  const checks: PullRequestCheck[] = (detail?.checks ?? []).map((check) => ({
    name: check.name,
    status: normalizePullRequestCheckStatus(check.status),
    description: check.description,
    url: check.url,
    ...(check.required === undefined ? {} : { required: check.required }),
    ...(check.placeholder === undefined ? {} : { placeholder: check.placeholder }),
  }));
  const mergeCapabilities = detail?.mergeCapabilities ?? {
    merge: false,
    squash: false,
    rebase: false,
  };
  return {
    provider: v1Summary.provider,
    capabilities: readOnlyPullRequestCapabilities(),
    viewerPermissions: readOnlyPullRequestViewerPermissions(),
    projectId: v1Summary.projectId,
    projectTitle: summary.repository,
    workspaceRoot: cwd,
    repository: v1Summary.repository,
    number: v1Summary.number,
    title: v1Summary.title,
    body: detail?.body ?? "",
    url: v1Summary.url,
    author: summary.author ?? null,
    state: v1Summary.state,
    isDraft: summary.isDraft,
    mergeability: normalizePullRequestMergeability(summary.mergeability),
    ...(summary.rebaseRequired === undefined ? {} : { rebaseRequired: summary.rebaseRequired }),
    additions: summary.additions ?? 0,
    deletions: summary.deletions ?? 0,
    changedFiles: summary.changedFiles ?? 0,
    headBranch: v1Summary.headBranch,
    ...(detail?.headSha === undefined ? {} : { headSha: detail.headSha }),
    baseBranch: v1Summary.baseBranch,
    createdAt: v1Summary.updatedAt,
    updatedAt: v1Summary.updatedAt,
    ...(v1Summary.observedAt === undefined ? {} : { observedAt: v1Summary.observedAt }),
    mergedAt: v1Summary.state === "merged" ? v1Summary.updatedAt : null,
    closedAt: v1Summary.state === "closed" ? v1Summary.updatedAt : null,
    reviewers: detail?.reviewers ?? [],
    labels: [],
    checks,
    mergeCapabilities,
  };
}

interface ObservationEntry {
  summary: PullRequestSummary | null;
  detail: PullRequestDetail | null;
  readonly listeners: Set<() => void>;
}

const observations = new Map<string, ObservationEntry>();
/** Pull requests whose last answer stays after nothing shows them; each holds the whole description and its checks. */
export const MAX_KEPT_OBSERVATIONS = 64;

function getOrCreateObservation(key: string): ObservationEntry {
  let entry = observations.get(key);
  if (entry === undefined) {
    entry = { summary: null, detail: null, listeners: new Set() };
    observations.set(key, entry);
    trimOldest(observations, { max: MAX_KEPT_OBSERVATIONS, inUse: (_key, held) => held.listeners.size > 0 });
  }
  return entry;
}

function readObservedSummary(key: string): PullRequestSummary | null {
  return observations.get(key)?.summary ?? null;
}

function readObservedDetail(key: string): PullRequestDetail | null {
  return observations.get(key)?.detail ?? null;
}

function summariesEqual(a: PullRequestSummary, b: PullRequestSummary): boolean {
  return (
    a.state === b.state &&
    a.isDraft === b.isDraft &&
    a.title === b.title &&
    a.url === b.url &&
    a.updatedAt === b.updatedAt &&
    a.headBranch === b.headBranch &&
    a.baseBranch === b.baseBranch &&
    a.reviewDecision === b.reviewDecision &&
    a.checksState === b.checksState &&
    a.mergeability === b.mergeability
  );
}

function checksEqual(a: ReadonlyArray<PullRequestCheck>, b: ReadonlyArray<PullRequestCheck>): boolean {
  return (
    a.length === b.length &&
    a.every((check, index) => {
      const other = b[index];
      return (
        other !== undefined &&
        check.name === other.name &&
        check.status === other.status &&
        check.description === other.description &&
        check.url === other.url &&
        check.required === other.required &&
        check.placeholder === other.placeholder
      );
    })
  );
}

function actorLogins(actors: PullRequestDetail["reviewers"]): string {
  return actors.map((actor) => actor.login).join("\u0000");
}

// Detail-only fields the PR surfaces render that can change while the summary (and its updatedAt) stays the same:
// CI checks, body, head commit, requested reviewers and merge methods. Summary-derived fields are covered by summariesEqual.
function detailFieldsEqual(a: PullRequestDetail, b: PullRequestDetail): boolean {
  return (
    a.body === b.body &&
    a.headSha === b.headSha &&
    checksEqual(a.checks, b.checks) &&
    actorLogins(a.reviewers) === actorLogins(b.reviewers) &&
    a.mergeCapabilities.merge === b.mergeCapabilities.merge &&
    a.mergeCapabilities.squash === b.mergeCapabilities.squash &&
    a.mergeCapabilities.rebase === b.mergeCapabilities.rebase
  );
}

function recordObservation(
  wireSummary: WirePullRequestSummary,
  wireDetail: WirePullRequestDetail | undefined,
  projectId: ProjectId,
  cwd: string,
): { readonly summary: PullRequestSummary; readonly detail: PullRequestDetail } {
  const key = pullRequestKey(summaryToRef(wireSummary));
  const entry = getOrCreateObservation(key);
  const incomingSummary = toV1PullRequestSummary(wireSummary, projectId);
  const incomingDetail = toV1PullRequestDetail(wireSummary, wireDetail, projectId, cwd);
  const nextSummary = newestPullRequestSummary(entry.summary, incomingSummary) ?? incomingSummary;
  const summaryChanged = entry.summary === null || !summariesEqual(entry.summary, nextSummary);
  const detailChanged =
    entry.detail === null ||
    summaryChanged ||
    (wireDetail !== undefined && nextSummary === incomingSummary && !detailFieldsEqual(entry.detail, incomingDetail));
  if (summaryChanged) entry.summary = nextSummary;
  if (detailChanged) entry.detail = incomingDetail;
  if (summaryChanged || detailChanged) {
    for (const listener of [...entry.listeners]) listener();
  }
  return { summary: entry.summary ?? incomingSummary, detail: entry.detail ?? incomingDetail };
}

function subscribeObservation(key: string, listener: () => void): () => void {
  const entry = getOrCreateObservation(key);
  entry.listeners.add(listener);
  return () => {
    entry.listeners.delete(listener);
    if (entry.listeners.size === 0 && entry.summary === null && entry.detail === null) {
      observations.delete(key);
    }
  };
}

interface PortWatchEntry {
  refCount: number;
  readonly stop: () => void;
}

const portWatches = new WeakMap<ForgePort, Map<string, PortWatchEntry>>();
interface CachedSubscriber {
  readonly subscribe: SubscribeFn;
  /** Components subscribed through it now: a new function would make them subscribe again, and read the host again. */
  live: number;
  /** When a render last asked for it with nobody subscribed; null once a component subscribed. */
  awaited: number | null;
}
/** A component subscribes right after its render commits. One that has not by now was given up. */
const AWAITED_SUBSCRIBER_MS = 10_000;
const subscriberInUse = ({ live, awaited }: CachedSubscriber): boolean =>
  live > 0 || (awaited !== null && Date.now() - awaited < AWAITED_SUBSCRIBER_MS);
type SubscriberCache = Map<string, CachedSubscriber>;
/** Subscribers kept per cache; one a component uses is kept past it. */
export const MAX_CACHED_PULL_REQUEST_SUBSCRIBERS = 256;
const portSubscribeCache = new WeakMap<ForgePort, SubscriberCache>();
const cacheOnlySubscribeCache: SubscriberCache = new Map();
/** Every subscriber cache, for the reclaim pass. Weak, so a closed client's port still goes with its cache. */
const subscriberCaches = new Set<WeakRef<SubscriberCache>>([new WeakRef(cacheOnlySubscribeCache)]);
const noopSubscribe: SubscribeFn = () => () => {};

registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  for (const ref of subscriberCaches) {
    const cache = ref.deref();
    if (cache === undefined) subscriberCaches.delete(ref);
    else for (const [key, entry] of cache) if (!subscriberInUse(entry)) cache.delete(key);
  }
});

/** The one subscribe function of key, so a render hands useSyncExternalStore the same one again. */
function cachedSubscriber(cache: SubscriberCache, key: string, subscribe: SubscribeFn): SubscribeFn {
  const known = cache.get(key);
  if (known !== undefined) {
    if (known.live === 0) known.awaited = Date.now();
    // Newest last.
    cache.delete(key);
    cache.set(key, known);
    return known.subscribe;
  }
  const entry: CachedSubscriber = {
    live: 0,
    awaited: Date.now(),
    subscribe: (listener) => {
      const stop = subscribe(listener);
      entry.live += 1;
      entry.awaited = null;
      let stopped = false;
      return () => {
        if (stopped) return;
        stopped = true;
        entry.live -= 1;
        stop();
      };
    },
  };
  cache.set(key, entry);
  if (cache.size > MAX_CACHED_PULL_REQUEST_SUBSCRIBERS) {
    trimOldest(cache, { max: MAX_CACHED_PULL_REQUEST_SUBSCRIBERS, inUse: (_key, held) => subscriberInUse(held) });
  }
  return entry.subscribe;
}

function retainPortWatch(
  port: ForgePort,
  cwd: string,
  reference: WirePullRequestRef,
  projectId: ProjectId,
  client: HostClient | null,
): () => void {
  const key = pullRequestKey(reference);
  const watchKey = `${cwd}\u0000${key}`;
  let byKey = portWatches.get(port);
  if (byKey === undefined) {
    byKey = new Map();
    portWatches.set(port, byKey);
  }
  let entry = byKey.get(watchKey);
  if (entry === undefined) {
    let active = true;
    let readSeq = 0;
    // A refresh read asks the host for fresh data (refresh: true skips the port's and the host's caches; v1 prMethods.ts
    // marks a read owed after a moved epoch and sends refresh on it).
    const read = (refresh: boolean) => {
      const seq = ++readSeq;
      void port
        .getPullRequest({ cwd, pullRequest: reference, includeDetail: false, ...(refresh ? { refresh: true } : {}) })
        .then((loaded) => {
          if (!active || seq !== readSeq) return;
          recordObservation(loaded.summary, loaded.detail, projectId, cwd);
        })
        .catch(() => {
          // Degrade cleanly when forge is unavailable, PR is inaccessible, or host disconnects.
        });
    };
    read(false);
    // C-3b: the host says its pull request data may have changed: read it again.
    const stopRefresh = watchPullRequestRefreshRevision(client, () => {
      if (active && port.isEnabled()) read(true);
    });
    const unsubPr = port.subscribePullRequest(
      { cwd, pullRequest: reference },
      (nextDetail) => {
        if (!active) return;
        recordObservation(nextDetail.summary, nextDetail, projectId, cwd);
      },
      () => {
        // Degrade cleanly on subscription errors.
      },
    );
    entry = {
      refCount: 0,
      stop: () => {
        active = false;
        stopRefresh();
        unsubPr();
      },
    };
    byKey.set(watchKey, entry);
  }
  entry.refCount += 1;
  const activeEntry = entry;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    activeEntry.refCount -= 1;
    if (activeEntry.refCount <= 0) {
      activeEntry.stop();
      if (byKey.get(watchKey) === activeEntry) byKey.delete(watchKey);
    }
  };
}

function stablePullRequestSubscriber(
  port: ForgePort,
  enabled: boolean,
  cwd: string | null,
  normalized: NormalizedPullRequestInput | null,
  client: HostClient | null,
): SubscribeFn {
  if (normalized === null) return noopSubscribe;
  const ref: WirePullRequestRef = {
    host: normalized.host,
    repository: normalized.repository,
    number: normalized.number,
  };
  const key = pullRequestKey(ref);
  if (!enabled || cwd === null) {
    return cachedSubscriber(cacheOnlySubscribeCache, key, (listener) => subscribeObservation(key, listener));
  }
  const cacheKey = `${cwd}\u0000${key}\u0000${normalized.projectId}`;
  let byKey = portSubscribeCache.get(port);
  if (byKey === undefined) {
    byKey = new Map();
    portSubscribeCache.set(port, byKey);
    subscriberCaches.add(new WeakRef(byKey));
  }
  return cachedSubscriber(byKey, cacheKey, (listener) => {
    const stopObs = subscribeObservation(key, listener);
    const stopWatch = retainPortWatch(port, cwd, ref, normalized.projectId, client);
    return () => {
      stopWatch();
      stopObs();
    };
  });
}

export function useSharedPullRequestSummary(
  environmentId: EnvironmentId | null,
  reference: unknown,
  live = true,
): PullRequestSummary | null {
  const normalized = environmentId === null ? null : normalizePullRequestInput(reference);
  const client = useOptionalHostClient() ?? appAtomRegistry.get(timelineHostAtom);
  const liveForge = live && normalized !== null;
  const enabledPort = useEnabledForgePort(client, liveForge);
  const port = enabledPort ?? getForgePort(client);
  const cwd = liveForge && enabledPort !== null ? resolveForgeCwd(normalized, client) : null;
  const key =
    normalized === null
      ? null
      : pullRequestKey({
          host: normalized.host,
          repository: normalized.repository,
          number: normalized.number,
        });
  return useSyncExternalStore(
    stablePullRequestSubscriber(port, enabledPort !== null && liveForge, cwd, normalized, client),
    () => (key === null ? null : readObservedSummary(key)),
    () => null,
  );
}

type DetailResult = AsyncResult.AsyncResult<PullRequestDetail, Error>;

const detailAtomFamily = Atom.family((serialized: string) => {
  const normalized = JSON.parse(serialized) as NormalizedPullRequestInput;
  const ref: WirePullRequestRef = {
    host: normalized.host,
    repository: normalized.repository,
    number: normalized.number,
  };
  const key = pullRequestKey(ref);

  return Atom.make((get): DetailResult => {
    let live = true;
    let generation = 0;
    let stopPrSub: (() => void) | null = null;
    let stopCapWatch: (() => void) | null = null;
    let stopRefreshWatch: (() => void) | null = null;

    const stopLivePr = () => {
      stopPrSub?.();
      stopPrSub = null;
      stopRefreshWatch?.();
      stopRefreshWatch = null;
    };

    const stopObs = subscribeObservation(key, () => {
      if (!live) return;
      const observed = readObservedDetail(key);
      if (observed !== null) get.setSelf(AsyncResult.success(observed));
    });

    get.addFinalizer(() => {
      live = false;
      generation += 1;
      stopLivePr();
      stopCapWatch?.();
      stopCapWatch = null;
      stopObs();
    });

    const client = get(timelineHostAtom) ?? appAtomRegistry.get(timelineHostAtom);
    const cached = readObservedDetail(key);

    if (
      client !== null &&
      typeof client.watchForgeCapability === "function" &&
      typeof client.pullRequestGet === "function"
    ) {
      const read = (cwd: string, refresh: boolean) => {
        const currentGen = ++generation;
        // A refresh read that fails keeps a detail already shown (the next epoch reads again); a first read shows it.
        const keepShown = () => {
          const shown = get.self<DetailResult>();
          return refresh && Option.isSome(shown) && AsyncResult.isSuccess(shown.value);
        };
        void client
          .pullRequestGet({ cwd, pullRequest: ref, includeDetail: true, ...(refresh ? { refresh: true } : {}) })
          .then((result) => {
            if (!live || currentGen !== generation) return;
            if (!result.ok) {
              if (keepShown()) return;
              get.setSelf(
                AsyncResult.failure(
                  Cause.fail(new Error(result.error?.message ?? webT("forge.prLoadFailed"))),
                ),
              );
              return;
            }
            const wireDetail = result.value?.pullRequestDetail;
            const wireSummary = result.value?.pullRequest ?? wireDetail?.summary;
            if (!wireSummary) return;
            const recorded = recordObservation(wireSummary, wireDetail, normalized.projectId, cwd);
            get.setSelf(AsyncResult.success(recorded.detail));
          })
          .catch((error: unknown) => {
            if (!live || currentGen !== generation) return;
            if (keepShown()) return;
            get.setSelf(
              AsyncResult.failure(
                Cause.fail(error instanceof Error ? error : new Error(String(error))),
              ),
            );
          });
      };
      const load = () => {
        const cwd = resolveForgeCwd(normalized, client);
        if (cwd === null) return;
        read(cwd, false);
        stopLivePr();
        if (typeof client.subscribePullRequest === "function") {
          stopPrSub = client.subscribePullRequest(
            { cwd, pullRequest: ref },
            (nextDetail) => {
              if (!live) return;
              const recorded = recordObservation(
                nextDetail.summary,
                nextDetail,
                normalized.projectId,
                cwd,
              );
              get.setSelf(AsyncResult.success(recorded.detail));
            },
            () => {
              // Degrade cleanly on subscription errors.
            },
          );
        }
        // C-3b: each moved refresh epoch reads the detail again with refresh (the live subscription above stays as it
        // is). The watch lives only while the forge capability is on: stopLivePr ends it with the subscription.
        stopRefreshWatch = watchPullRequestRefreshRevision(client, () => {
          if (!live) return;
          const nextCwd = resolveForgeCwd(normalized, client);
          if (nextCwd !== null) read(nextCwd, true);
        });
      };

      stopCapWatch = client.watchForgeCapability((flag) => {
        if (!live) return;
        if (flag === true) {
          load();
        } else {
          generation += 1;
          stopLivePr();
        }
      });
    }

    return cached !== null ? AsyncResult.success(cached) : AsyncResult.initial(false);
  }).pipe(
    Atom.setIdleTTL(PULL_REQUEST_IDLE_TTL_MS),
    Atom.withLabel(`goat2-pull-requests:detail:${key}`),
  );
});

function detailAtomFor(target: {
  readonly environmentId: EnvironmentId;
  readonly input: unknown;
}): Atom.Atom<DetailResult> | null {
  const normalized = normalizePullRequestInput(target.input);
  if (normalized === null) return null;
  return detailAtomFamily(JSON.stringify(normalized));
}

export function linkedPullRequestDetailAtom(target: {
  readonly environmentId: EnvironmentId;
  readonly input: unknown;
}): Atom.Atom<DetailResult> | null {
  return detailAtomFor(target);
}

export const pullRequestEnvironment = {
  detail(target: {
    readonly environmentId: EnvironmentId;
    readonly input: unknown;
  }): Atom.Atom<DetailResult> | null {
    return detailAtomFor(target);
  },
};

/** Records every pull request from a multi-PR `ThreadPullRequestStatus` into shared observations. */
export function recordThreadPullRequestObservations(
  status: WireThreadPullRequestStatus,
  options?: {
    readonly projectId?: ProjectId;
    readonly cwd?: string;
    readonly currentBranch?: string | null;
  },
): PullRequestSummary[] {
  const projectId = options?.projectId ?? ProjectId.make("forge");
  const cwd = options?.cwd ?? "";
  const detailKey = status.detail ? pullRequestKey(summaryToRef(status.detail.summary)) : null;
  return resolveThreadPullRequests(status, options?.currentBranch).map((summary) => {
    const key = pullRequestKey(summaryToRef(summary));
    const matchingDetail = detailKey === key ? status.detail : undefined;
    return recordObservation(summary, matchingDetail, projectId, cwd).summary;
  });
}

/** Clears module-level PR observation caches (for unit tests). */
export function resetPullRequestObservationsForTests(): void {
  observations.clear();
  cacheOnlySubscribeCache.clear();
}
