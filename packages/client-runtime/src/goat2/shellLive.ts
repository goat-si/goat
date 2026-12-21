// Helpers of the live shell (shellMethod.ts) kept apart so that file stays small: value equality for project rows,
// one per-flush index of remote machines' cards and inbox items, and the throttle of the persisted baseline.
import type { OrchestrationProjectShell } from "@goat2/contracts";
import { createPersistThrottle, HostClientCore, type CacheSnapshot, type CacheStorage, type FleetFeed, type ProjectsFeed, type HostAccessRefusal, type HostConnectionState } from "@goat2/client";
import type { DecisionItem, ThreadCard, HostFrame, HostSettings, Project } from "@goat2/contracts-rs";
import { DateTime } from "effect";

import { makeLauncherOwnerIndex, type LauncherOwnerIndex, type LocalLauncherIds } from "./launcherOwner.ts";

export function valuesEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (DateTime.isDateTime(a) && DateTime.isDateTime(b)) {
    return DateTime.toEpochMillis(a) === DateTime.toEpochMillis(b);
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!valuesEqual(a[i], b[i])) return false;
    }
    return true;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    if (!Object.prototype.hasOwnProperty.call(right, key)) return false;
    if (!valuesEqual(left[key], right[key])) return false;
  }
  return true;
}

export function projectShellEquals(
  a: OrchestrationProjectShell | undefined,
  b: OrchestrationProjectShell | undefined,
): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.hasCustomTitle === b.hasCustomTitle &&
    a.workspaceRoot === b.workspaceRoot &&
    a.defaultThreadEnvMode === b.defaultThreadEnvMode &&
    a.autoPull === b.autoPull &&
    a.faviconPath === b.faviconPath &&
    valuesEqual(a.createdAt, b.createdAt) &&
    valuesEqual(a.updatedAt, b.updatedAt) &&
    valuesEqual(a.pinnedAt, b.pinnedAt) &&
    valuesEqual(a.archivedAt, b.archivedAt) &&
    valuesEqual(a.defaultModelSelection, b.defaultModelSelection) &&
    valuesEqual(a.repositoryIdentity, b.repositoryIdentity) &&
    valuesEqual(a.projectIcon, b.projectIcon) &&
    valuesEqual(a.scripts, b.scripts)
  );
}

export const isPromiseLike = <T>(value: unknown): value is PromiseLike<T> =>
  value !== null &&
  (typeof value === "object" || typeof value === "function") &&
  "then" in value &&
  typeof (value as { then?: unknown }).then === "function";

/**
 * A remote machine's cards (without "machine", keyed by thread id) and inbox items, built once per flush on first
 * use. Projecting a remote card used to walk every card and every inbox item of every machine, so a flush of k
 * remote cards cost k x all cards (PERF fleet: O(machines^2) per second as the fleet grows).
 */
export interface RemoteMachineScope {
  readonly cards: (nodeId: string) => ReadonlyMap<string, ThreadCard>;
  readonly inbox: (nodeId: string) => ReadonlyArray<DecisionItem>;
  readonly inboxByThreadId?: (nodeId: string) => ReadonlyMap<string, DecisionItem>;
  /** Which machine holds a card's launcher (launcherOwner.ts), over the same cards. */
  readonly launchers: LauncherOwnerIndex;
}

const EMPTY_CARDS: ReadonlyMap<string, ThreadCard> = new Map();
const EMPTY_INBOX: ReadonlyArray<DecisionItem> = [];
const EMPTY_INBOX_BY_THREAD_ID: ReadonlyMap<string, DecisionItem> = new Map();

export function makeRemoteMachineScope(
  byKey: ReadonlyMap<string, ThreadCard>,
  inbox: ReadonlyArray<DecisionItem>,
  local: LocalLauncherIds = {},
  /** An index already kept current over `byKey` (the live shell's): reused, where a new one walks every card. */
  launchers: LauncherOwnerIndex = makeLauncherOwnerIndex(byKey.values(), local),
  /** Optional incremental per-node remote card index maintained by `subscribeGoat2Shell`. */
  preindexedCardsByNode?: ReadonlyMap<string, ReadonlyMap<string, ThreadCard>>,
  /** Optional pre-indexed per-node remote inbox items maintained by `subscribeGoat2Shell`. */
  preindexedInboxByNode?: ReadonlyMap<string, ReadonlyArray<DecisionItem>>,
  /** Optional pre-indexed per-node open inbox map keyed by threadId. */
  preindexedInboxByThreadIdByNode?: ReadonlyMap<string, ReadonlyMap<string, DecisionItem>>,
): RemoteMachineScope {
  let cardsByNode: ReadonlyMap<string, ReadonlyMap<string, ThreadCard>> | undefined = preindexedCardsByNode;
  let inboxByNode: ReadonlyMap<string, ReadonlyArray<DecisionItem>> | undefined = preindexedInboxByNode;
  let inboxByThreadIdByNode: ReadonlyMap<string, ReadonlyMap<string, DecisionItem>> | undefined =
    preindexedInboxByThreadIdByNode;
  const ensureInboxIndexes = () => {
    if (inboxByNode !== undefined && inboxByThreadIdByNode !== undefined) return;
    const nextByNode = new Map<string, Array<DecisionItem>>();
    const nextByThread = new Map<string, Map<string, DecisionItem>>();
    for (const item of inbox) {
      if (!item.machine) continue;
      const { machine, ...local } = item;
      let scoped = nextByNode.get(machine.nodeId);
      if (scoped === undefined) nextByNode.set(machine.nodeId, (scoped = []));
      scoped.push(local);
      if (local.status === "open" && local.dock?.threadId && local.dock?.requestId) {
        let byThread = nextByThread.get(machine.nodeId);
        if (byThread === undefined) nextByThread.set(machine.nodeId, (byThread = new Map()));
        if (!byThread.has(local.dock.threadId)) byThread.set(local.dock.threadId, local);
      }
    }
    inboxByNode = nextByNode;
    inboxByThreadIdByNode = nextByThread;
  };
  return {
    launchers,
    cards: (nodeId) => {
      if (cardsByNode === undefined) {
        const nextByNode = new Map<string, Map<string, ThreadCard>>();
        for (const candidate of byKey.values()) {
          if (!candidate.machine) continue;
          const { machine, ...local } = candidate;
          let scoped = nextByNode.get(machine.nodeId);
          if (scoped === undefined) nextByNode.set(machine.nodeId, (scoped = new Map()));
          scoped.set(candidate.id, local);
        }
        cardsByNode = nextByNode;
      }
      return cardsByNode.get(nodeId) ?? EMPTY_CARDS;
    },
    inbox: (nodeId) => {
      ensureInboxIndexes();
      return inboxByNode?.get(nodeId) ?? EMPTY_INBOX;
    },
    inboxByThreadId: (nodeId) => {
      ensureInboxIndexes();
      return inboxByThreadIdByNode?.get(nodeId) ?? EMPTY_INBOX_BY_THREAD_ID;
    },
  };
}

/** How often the live shell writes its baseline (cursor + every card) for a cold start, at most. */
export const SHELL_BASELINE_PERSIST_EVERY_MS = 15_000;

// Flushes of every open persist throttle (live shells and threads), so a backgrounding app writes what is pending.
const livePersistenceThrottles = new Set<() => void>();

/** Writes every pending throttled shell/thread baseline now (mobile calls it when the app leaves the foreground). */
export function flushGoat2PendingPersistence(): void {
  for (const flush of livePersistenceThrottles) flush();
}

/**
 * Runs "write" at once when idle, then at most once per "everyMs" while requests keep coming (the last request
 * of a window runs when it ends). Encoding the baseline is O(cards); a fleet advances the cursor several times a
 * second. Timers only, so it follows the clock the shell's own batching uses.
 */
export function makePersistThrottle(write: () => void, everyMs: number) {
  const throttle = createPersistThrottle<ReturnType<typeof setTimeout>>(write, everyMs, {
    setTimeout: (callback, ms) => setTimeout(callback, ms),
    clearTimeout: (handle) => clearTimeout(handle),
  });
  // close() writes a pending request and resets the window; a later request (threads close on a cursor reset and
  // keep going) writes at once and registers again.
  const flush = () => throttle.close();
  livePersistenceThrottles.add(flush);
  return {
    request: () => {
      livePersistenceThrottles.add(flush);
      throttle.request();
    },
    flush,
    close: () => {
      livePersistenceThrottles.delete(flush);
      throttle.close();
    },
  };
}

// Session boundary for renderers sharing the same client across socket reconnects.
// Keep ordinary subscription replay on transport loss. A revoked owner cannot replay
// an old feed, accept a late result or reconnect a retired transport.
type DisplaySnapshot = CacheSnapshot & { readonly sidebarProjects?: readonly Project[] };

// Attach labels to the existing coalesced shell write. Do not replay projects to the
// command palette, script runner, Settings, or any RPC consumer before a live answer.
function sidebarCache(cache: CacheStorage | null) {
  const display = { projects: [] as readonly Project[] };
  const storage: CacheStorage | null = cache && {
    ...cache,
    load() {
      const saved: DisplaySnapshot | null = cache.load();
      display.projects = saved?.sidebarProjects ?? [];
      return saved;
    },
    save(snapshot) {
      const saved: DisplaySnapshot = { ...snapshot, sidebarProjects: display.projects };
      cache.save(saved);
    },
    clear() { display.projects = []; cache.clear?.(); },
  };
  return { display, storage };
}

let nextRendererSession = 0;

export class SessionHostClient extends HostClientCore {
  readonly rendererSession = ++nextRendererSession;
  readonly storageScope: string | null;
  private readonly display: { projects: readonly Project[] };
  private retired = false;
  // #6216: the shared feeds replay history for display. Only a wire publication on the current
  // subscription, never a watcher replay, confirms a fleet or settings value for routing new work.
  private fleetReceivedOn: string | null = null;
  private settingsReceivedOn: string | null = null;

  protected override publishFleet(feed: FleetFeed) {
    this.fleetReceivedOn = feed.snapshot && !feed.unavailable ? this.fleetSubId : null;
    super.publishFleet(feed);
  }

  protected override notifySettingsWatchers(settings: HostSettings | null) {
    this.settingsReceivedOn = settings ? this.settingsSubId : null;
    super.notifySettingsWatchers(settings);
  }

  /** True until the current fleet subscription has delivered its own snapshot. */
  get fleetAwaitingSnapshot() {
    return !this.fleetSubId || this.fleetReceivedOn !== this.fleetSubId;
  }

  /** True until the current settings subscription has delivered its own settings. */
  get settingsAwaitingSnapshot() {
    return !this.settingsSubId || this.settingsReceivedOn !== this.settingsSubId;
  }

  get sidebarProjects() { return this.lastProjects?.projects ?? this.display.projects; }

  protected override publishProjects(feed: ProjectsFeed) {
    super.publishProjects(feed);
    if (!this.cache || this.snapshot.accessRefused) return;
    this.display.projects = feed.projects.slice(0, 200).map(({ id, title, workspaceRoot, pinnedAt, archivedAt, createdAt, updatedAt, deletedAt }) => ({
      id, title, workspaceRoot, pinnedAt: pinnedAt ?? null, archivedAt: archivedAt ?? null,
      createdAt, updatedAt, deletedAt, scripts: [], defaultModelSelection: null, repositoryActionsEnabled: false,
    }));
    this.saveCache();
  }

  protected override onFrame(frame: HostFrame) {
    if (this.retired || this.snapshot.accessRefused) return;
    if (frame.type === "error" && frame.subId && ["permission_denied", "unauthenticated", "access_denied", "forbidden"].includes(frame.code)) {
      // The base fleet reducer keeps history on ordinary feed failures. A denial has no history.
      if (frame.subId === this.fleetSubId) this.lastFleet = null;
      if (frame.subId === this.inboxSubId) {
        this.inboxSubId = null;
        this.clearInboxPartial();
        this.publishInbox({ loaded: true, items: [], unavailable: frame.code });
        return;
      }
    }
    super.onFrame(frame);
  }

  // Inbox contains private question bodies. Card counts are a separate display feed.
  protected override onState(state: HostConnectionState) {
    if (this.retired) return;
    if (state !== "open") this.lastInbox = null;
    this.fleetReceivedOn = this.settingsReceivedOn = null;
    super.onState(state);
  }

  get liveInbox() {
    return this.snapshot.connection === "open" && !this.snapshot.accessRefused ? this.lastInbox : null;
  }

  protected override onRefusal(reason: HostAccessRefusal) {
    super.onRefusal(reason);
    this.set({ usageLedger: null });
    this.lastProviders = null;
    this.lastSettings = null;
    this.lastAppearance = null;
    this.publishProviderFeed({ providers: null, status: "refused", refusal: reason });
    this.publishProjects({ projects: [], unavailable: reason });
    this.publishProjectClones({ clones: [], unavailable: reason });
    this.publishFleet({ snapshot: null, unavailable: reason });
    this.publishInbox({ loaded: false, items: [], unavailable: reason });
    this.lastInbox = null;
    for (const notify of this.connectionListeners) notify();
  }

  retire() {
    if (this.retired) return;
    this.onRefusal("authentication");
    this.onState("closed");
    this.retired = true;
    this.close();
  }

  constructor(transport: ConstructorParameters<typeof HostClientCore>[0], opts: ConstructorParameters<typeof HostClientCore>[1] & { storageScope?: string | null }) {
    const { display, storage } = sidebarCache(opts.cache);
    super(transport, { ...opts, cache: storage });
    this.display = display;
    this.storageScope = opts.storageScope ?? null;
    this.watchHostStatus((status, event) => {
      if (event === "reset" || status?.botWorkLedger || !this.snapshot.state.botWork) return;
      const { botWork: _removed, ...state } = this.snapshot.state;
      this.setState(state);
    });
  }
}
