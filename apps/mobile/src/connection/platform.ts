import { Goat2MachineIdentity } from "./goat2RuntimeBridge";
import { setMobileFleetHidden } from "@goat2/client/fleet-interest";
import { mobileGoat2MachineIdentity } from "./goat2Session";
import { makeMobileCloudSession } from "./cloud-session";
import { ClientCapabilities, PlatformConnectionSource } from "@goat2/client-runtime/platform";
import { attachMobileClientCore, resolveClientCoreNative } from "./client-core";
import { PenSocket, resetPenSocketBackoffOnNetworkChange } from "./penSocket";
import { rustPenDirectHints } from "./penDirectAddrs";
import { resolveRustPenAdapter } from "./penTransportBridge";
import { forgetPenPathsEverywhere } from "./penRustPaths";
import { notifyPenTransportAppBackgrounded, notifyPenTransportAppForegrounded } from "./penTransportSwitch";
import { penPairingServices } from "./penPairingServices";
import {
  ConnectionBlockedError,
  ConnectionTransientError,
  Connectivity,
  Wakeups,
} from "@goat2/client-runtime/connection";
import { managedRelayAccountChanges, managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import Constants from "expo-constants";
import * as Network from "expo-network";
import { AppState, Platform } from "react-native";
import { subscribeAndroidBlur } from "../lib/appState";

import { isForegroundHandoffActive } from "../lib/foreground-handoff";
import { authClientMetadata } from "../lib/authClientMetadata";
import * as Runtime from "../lib/runtime";
import * as MobileStorage from "../persistence/mobile-storage";
import { loadPenShell } from "./penShell";
import { appAtomRegistry } from "../state/atom-registry";
import {
  FOREGROUND_WAKE_WATCH_INTERVAL_MS,
  type MobileAccountRoomNetworkState,
  createNetworkPathChangeTracker,
  detectForegroundClockJump,
  mapNetworkStateToAccountRoomState,
  mobileApplicationActiveWakeup,
} from "./app-state-wakeups";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  mobileSocketGovernor,
} from "./governor-instance";
import { flushGoat2CursorPersistenceSync } from "./cursor-persistence";
import type { MobileSocketGovernor } from "./mobile-socket-governor";
import * as ConnectionStorage from "./storage";
import { layerEnvironmentOwnedDataCleanup } from "./environment-owned-data-cleanup";
import {
  PEN_TUNNEL_EVICTION_WAIT_MS,
  evictNativePenTunnelSessions,
  penTunnelEvictionSettled,
  resetPenHttpAfterResume,
} from "./penHttpTunnel";
import { offlineRevocation as appOfflineRevocation, type OfflineRevocation } from "./offlineRevocation";
import {
  FORGET_RELAY_WINNERS_WAIT_MS,
  startMobileDirectReRace,
  type MobileDirectReRace,
  type MobileDirectReRaceNetworkState,
} from "./directReRace";
import { attachMobileProactiveSocket } from "../features/goat-bot/proactiveClient";

export interface MobilePenSocketTarget {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly direct?: ReadonlyArray<string>;
  readonly phoneKeyRef: string;
  /** The machine's environment, once its identity is known: its offline data fails closed when it refuses this phone. */
  readonly environmentId?: string;
}

export interface CreateMobilePenSocketOptions {
  readonly capEnabled?: boolean;
  readonly governor?: MobileSocketGovernor;
  readonly loadNoiseKey?: (phoneKeyRef: string) => Promise<string>;
  /** A resume-race replacement: the governor lets it wait beside the resumed socket. */
  readonly racing?: boolean;
  /** The upgrade probe's dial: direct candidates first, and never while the app is in the background. */
  readonly preferDirect?: boolean;
  /** Where the machine's definite refusal goes (P9-2): the app's offline approval data by default. */
  readonly offlineRevocation?: Pick<OfflineRevocation, "refused">;
}

/**
 * Returns the socket governor only when the hybrid socket cap switch is active so
 * default uncapped builds never evict sockets against an uncapped registry.
 */
export function resolvePenSocketGovernor(
  capEnabled: boolean = MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  governor: MobileSocketGovernor = mobileSocketGovernor,
): MobileSocketGovernor | undefined {
  return capEnabled ? governor : undefined;
}

export function createMobilePenSocket(
  target: MobilePenSocketTarget,
  options: CreateMobilePenSocketOptions = {},
): PenSocket {
  const governor = resolvePenSocketGovernor(options.capEnabled, options.governor);
  const revocation = options.offlineRevocation ?? appOfflineRevocation;
  const loadNoiseKey =
    options.loadNoiseKey ??
    (async (phoneKeyRef: string) => {
      const { nativeSecretStore } = await import("../persistence/namespaced-secure-store");
      const key = await nativeSecretStore.getItemAsync(phoneKeyRef);
      if (key === null) throw new Error("Phone Pen identity is unavailable");
      return key;
    });
  const socket = new PenSocket({
    nodeId: target.nodeId,
    noisePub: target.noisePub,
    relays: [...target.relays],
    ...(target.direct !== undefined && target.direct.length > 0 ? { direct: [...target.direct] } : {}),
    ...(governor !== undefined ? { governor } : {}),
    ...(options.racing === true ? { racing: true } : {}),
    isForeground: () => AppState.currentState === "active",
    ...(options.preferDirect === true ? { preferDirect: true } : {}),
    loadNoiseKey: () => loadNoiseKey(target.phoneKeyRef),
    environmentId: target.environmentId ?? target.nodeId,
    attachClientCore: attachMobileClientCore,
    resolveClientCore: resolveClientCoreNative,
    ...(target.environmentId !== undefined
      ? { onNotListed: () => void revocation.refused(target.environmentId, target.phoneKeyRef) }
      : {}),
  });
  attachMobileProactiveSocket(socket, target.environmentId, target.nodeId);
  return socket;
}

/** What the platform hands the connection runtime for a Pen socket open (the replacement and upgrade dials included). */
export function penSocketOpenOptions(
  options: ClientCapabilities.Goat2PenSocketOpenOptions | undefined,
): CreateMobilePenSocketOptions {
  if (options?.replacement !== true) return {};
  return options.preferDirect === true ? { racing: true, preferDirect: true } : { racing: true };
}

/**
 * Native background marks (Android, see Pen addBackgroundQuiesceListener): the background releases run on them
 * because JS timers pause with the host. Silent on iOS and on a native build without the event.
 */
export function subscribePenBackgroundQuiesce(listener: () => void): () => void {
  let active = true;
  let subscription: { remove(): void } | null = null;
  void loadPenShell()
    .then((shell) => {
      if (!active) return;
      subscription = shell.addBackgroundQuiesceListener(() => listener());
    })
    .catch(() => undefined);
  return () => {
    active = false;
    subscription?.remove();
    subscription = null;
  };
}

/**
 * Ref-counted shared native LAN candidate listener: at most one native listener regardless of how many
 * machine leases watch for direct candidates, removed once the last lease ends.
 */
const lanCandidateSubscribers = new Map<string, Set<() => void>>();
let lanCandidateSubscriberCount = 0;
let lanCandidateGeneration = 0;
let lanCandidateNativeSubscription: { remove(): void } | null = null;

function subscribeLanCandidate(nodeId: string, listener: () => void): () => void {
  let active = true;
  let listeners = lanCandidateSubscribers.get(nodeId);
  if (listeners === undefined) {
    listeners = new Set();
    lanCandidateSubscribers.set(nodeId, listeners);
  }
  listeners.add(listener);
  lanCandidateSubscriberCount += 1;
  if (lanCandidateSubscriberCount === 1) {
    const generation = ++lanCandidateGeneration;
    void loadPenShell()
      .then((shell) => {
        if (
          lanCandidateSubscriberCount === 0 ||
          generation !== lanCandidateGeneration
        ) {
          return;
        }
        lanCandidateNativeSubscription = shell.addLanCandidateListener((event) => {
          const targets = lanCandidateSubscribers.get(event.nodeId);
          if (targets === undefined) return;
          for (const notify of [...targets]) notify();
        });
      })
      .catch(() => undefined);
  }
  return () => {
    if (!active) return;
    active = false;
    const targets = lanCandidateSubscribers.get(nodeId);
    if (targets !== undefined) {
      targets.delete(listener);
      if (targets.size === 0) lanCandidateSubscribers.delete(nodeId);
    }
    lanCandidateSubscriberCount = Math.max(0, lanCandidateSubscriberCount - 1);
    if (lanCandidateSubscriberCount === 0) {
      lanCandidateGeneration += 1;
      lanCandidateNativeSubscription?.remove();
      lanCandidateNativeSubscription = null;
    }
  };
}

/**
 * Emits each time LAN discovery resolves a new direct address for the node (debounced natively); a lease on a
 * relay then runs its upgrade probe soon. Silent on a native build without the event.
 */
export function penDirectCandidates(nodeId: string): Stream.Stream<void> {
  return Stream.callback<void>((queue) =>
    Effect.acquireRelease(
      Effect.sync(() => subscribeLanCandidate(nodeId, () => Queue.offerUnsafe(queue, undefined))),
      (stop) => Effect.sync(stop),
    ).pipe(Effect.asVoid),
  );
}

function networkStatus(state: Network.NetworkState): "unknown" | "offline" | "online" {
  if (state.isConnected === false) {
    return "offline";
  }
  if (state.isConnected === true) {
    return "online";
  }
  return "unknown";
}

/**
 * Called each time the app comes back: a return to the foreground, and a wake from sleep while GOAT stayed in the
 * foreground (the wake-watch clock jump below sends no app-state event). The network can change while the phone sleeps
 * without an event reaching JavaScript, so the direct re-race reads the path again here.
 */
const resumeListeners = new Set<() => void>();
/** Called only on a wake from sleep in the foreground; connectivity reads the network again (its own app-state listener covers returns). */
const sleepWakeListeners = new Set<() => void>();

/**
 * Every subscriber of the wakeups stream watches app state and the clock itself, so one return or one wake reaches
 * these listeners once per subscriber. Notifications this close together are the same event: only the first runs.
 * A foreground return arrives at once on every subscriber; a sleep wake within one wake-watch tick.
 */
export const RESUME_NOTIFY_COALESCE_MS = 1_000;
export const SLEEP_WAKE_NOTIFY_COALESCE_MS = FOREGROUND_WAKE_WATCH_INTERVAL_MS + 1_000;
let lastResumeNotifyAtMs: number | null = null;
let lastSleepWakeNotifyAtMs: number | null = null;

function sameEvent(lastAtMs: number | null, nowMs: number, windowMs: number): boolean {
  return lastAtMs !== null && nowMs >= lastAtMs && nowMs - lastAtMs < windowMs;
}

function notifyResumeListeners(nowMs: number): void {
  if (sameEvent(lastResumeNotifyAtMs, nowMs, RESUME_NOTIFY_COALESCE_MS)) return;
  lastResumeNotifyAtMs = nowMs;
  reportPenGoUse();
  for (const listener of [...resumeListeners]) listener();
}

/**
 * Mobile Pen L3-A: the app makes no Go Pen call, so the native record of Go use (GoatPenShell goNativeEntries) stays
 * empty. A device run logs "[pen-go-use]" on a foreground return or a network change if it is not (or cannot be read).
 */
export function reportPenGoUse(): void {
  void loadPenShell().then((shell) => {
    const entries = shell.goNativeEntries();
    if (entries !== null && entries.length === 0) return;
    console.warn("[pen-go-use] native=" + (entries === null ? "unknown" : entries.length + " [" + entries.join(",") + "]"));
  }, () => undefined);
}

function notifySleepWakeListeners(nowMs: number): void {
  // Each subscriber's wake-watch sees the same wake within one tick of the others: the first one notifies for all.
  if (sameEvent(lastSleepWakeNotifyAtMs, nowMs, SLEEP_WAKE_NOTIFY_COALESCE_MS)) return;
  lastSleepWakeNotifyAtMs = nowMs;
  for (const listener of [...sleepWakeListeners]) listener();
  lastResumeNotifyAtMs = nowMs;
  for (const listener of [...resumeListeners]) listener();
}

function listenOn(set: Set<() => void>, listener: () => void): { remove(): void } {
  set.add(listener);
  return { remove: () => void set.delete(listener) };
}

const appStateSubscribers = new Set<(state: string) => void>();
let appStateNativeSubscription: { remove(): void } | null = null;

const networkStateSubscribers = new Set<(state: Network.NetworkState) => void>();
let networkStateNativeSubscription: { remove(): void } | null = null;

/** Shared coordination state between networkPathChanges and wakeupChanges; reset when hubs drop to 0. */
let pendingBackgroundTransportChange = false;
let activeDirectReRace: MobileDirectReRace | null = null;
let latestObservedNetworkState: MobileDirectReRaceNetworkState | null = null;

function resetSharedPlatformStateIfIdle(): void {
  if (appStateSubscribers.size > 0 || networkStateSubscribers.size > 0) return;
  lastResumeNotifyAtMs = null;
  lastSleepWakeNotifyAtMs = null;
  pendingBackgroundTransportChange = false;
  latestObservedNetworkState = null;
  resetAccountRoomSyncState();
}

function subscribeAppState(listener: (state: string) => void): { remove(): void } {
  let active = true;
  if (appStateSubscribers.size === 0) {
    appStateNativeSubscription = AppState.addEventListener("change", (state) => {
      for (const subscriber of [...appStateSubscribers]) subscriber(state);
    });
  }
  appStateSubscribers.add(listener);
  return {
    remove: () => {
      if (!active) return;
      active = false;
      appStateSubscribers.delete(listener);
      if (appStateSubscribers.size === 0) {
        appStateNativeSubscription?.remove();
        appStateNativeSubscription = null;
        resetSharedPlatformStateIfIdle();
      }
    },
  };
}

function subscribeNetworkState(listener: (state: Network.NetworkState) => void): { remove(): void } {
  let active = true;
  if (networkStateSubscribers.size === 0) {
    networkStateNativeSubscription = Network.addNetworkStateListener((state) => {
      for (const subscriber of [...networkStateSubscribers]) subscriber(state);
    });
  }
  networkStateSubscribers.add(listener);
  return {
    remove: () => {
      if (!active) return;
      active = false;
      networkStateSubscribers.delete(listener);
      if (networkStateSubscribers.size === 0) {
        networkStateNativeSubscription?.remove();
        networkStateNativeSubscription = null;
        resetSharedPlatformStateIfIdle();
      }
    },
  };
}

/**
 * One native subscription for every subscriber. Each saved machine's supervisor and the registry subscribe the
 * connectivity and wakeup streams; a cold stream ran its app-state, expo-network and native path listeners, and the
 * work they start (tunnel eviction, the direct re-race, account room updates), once per subscriber. Shared, the
 * listeners start with the first subscriber and stop after the last one leaves.
 */
const shareChanges = <A>(changes: Stream.Stream<A>) => Stream.share(changes, { capacity: "unbounded" });

const connectivityChanges = Stream.callback<"unknown" | "offline" | "online">((queue) =>
    Effect.acquireRelease(
      Effect.sync(() => {
        let active = true;
        let eventSeq = 0;
        let lastEmitted: "unknown" | "offline" | "online" | undefined;
        let sawBackground = AppState.currentState === "background";
        let inactiveAtMs: number | null = AppState.currentState === "inactive" ? Date.now() : null;
        const emit = (status: "unknown" | "offline" | "online") => {
          if (status === lastEmitted) return;
          lastEmitted = status;
          Queue.offerUnsafe(queue, status);
        };
        const networkSubscription = subscribeNetworkState((state) => {
          eventSeq += 1;
          emit(networkStatus(state));
        });
        const refresh = () => {
          const readSeq = ++eventSeq;
          void Network.getNetworkStateAsync()
            .then((current) => {
              // Discard stale async reads if a newer live network event or newer refresh already landed.
              if (active && readSeq === eventSeq) {
                emit(networkStatus(current));
              }
            })
            .catch(() => undefined);
        };
        const appStateSubscription = subscribeAppState((state) => {
          if (state === "background") {
            sawBackground = true;
            inactiveAtMs = null;
            return;
          }
          if (state === "inactive") {
            if (!sawBackground && inactiveAtMs === null) {
              inactiveAtMs = Date.now();
            }
            return;
          }
          if (state === "active") {
            const briefInactive =
              !sawBackground &&
              inactiveAtMs !== null &&
              !detectForegroundClockJump(inactiveAtMs, Date.now());
            sawBackground = false;
            inactiveAtMs = null;
            // Always refresh on background->inactive->active, long inactive, or when not confirmed online.
            if (!briefInactive || lastEmitted !== "online") {
              refresh();
            }
          }
        });
        // A missed "online" event while the phone slept in the foreground would otherwise leave the supervisor parked
        // offline: that wake sends no app-state event.
        const sleepWakeSubscription = listenOn(sleepWakeListeners, refresh);
        return {
          close: () => {
            active = false;
            networkSubscription.remove();
            appStateSubscription.remove();
            sleepWakeSubscription.remove();
          },
        };
      }),
      ({ close }) => Effect.sync(close),
    ).pipe(Effect.asVoid),
);

export const layerConnectivity = Layer.effect(
  Connectivity.Connectivity,
  shareChanges(connectivityChanges).pipe(
    Effect.map((changes) =>
      Connectivity.Connectivity.of({
        status: Effect.tryPromise({
          try: () => Network.getNetworkStateAsync(),
          catch: () => undefined,
        }).pipe(
          Effect.match({
            onFailure: () => "unknown" as const,
            onSuccess: networkStatus,
          }),
        ),
        changes,
      }),
    ),
  ),
);

let accountRoomSyncInFlight = false;
let lastDeliveredAccountRoomState: MobileAccountRoomNetworkState | null = null;
let pendingAccountRoomOffline = false;
let pendingAccountRoomNext: MobileAccountRoomNetworkState | null = null;

function resetAccountRoomSyncState(): void {
  lastDeliveredAccountRoomState = null;
  pendingAccountRoomOffline = false;
  pendingAccountRoomNext = null;
}

async function runAccountRoomSync(initialState: MobileAccountRoomNetworkState): Promise<void> {
  let current: MobileAccountRoomNetworkState | null = initialState;
  try {
    while (current !== null) {
      if (current !== lastDeliveredAccountRoomState) {
        lastDeliveredAccountRoomState = current;
        try {
          // Every account room goes through the pairing group's routing (L2-A-wire), which tells each one on its backend.
          await penPairingServices().updateActiveAccountRoomsNetworkState(current);
        } catch {
          // Best-effort native room sync.
        }
      }
      if (pendingAccountRoomOffline) {
        pendingAccountRoomOffline = false;
        current = "offline";
      } else if (pendingAccountRoomNext !== null) {
        current = pendingAccountRoomNext;
        pendingAccountRoomNext = null;
      } else {
        current = null;
      }
    }
  } finally {
    accountRoomSyncInFlight = false;
  }
}

/**
 * Coalesces rapid account-room network state bursts to at most 1 in-flight + 1 pending slot while
 * preserving `"offline"` transitions and skipping consecutive identical states.
 */
function syncActiveAccountRoomsNetworkState(state: MobileAccountRoomNetworkState): void {
  if (!accountRoomSyncInFlight) {
    if (state === lastDeliveredAccountRoomState) return;
    accountRoomSyncInFlight = true;
    void runAccountRoomSync(state);
    return;
  }
  if (state === "offline") {
    pendingAccountRoomOffline = true;
    pendingAccountRoomNext = null;
    return;
  }
  pendingAccountRoomNext = state;
}

/** A native call that answers fallback instead of throwing (a native build or test double without the function). */
function nativeCall<T>(call: () => Promise<T>, fallback: T): Promise<T> {
  try {
    return call().catch(() => fallback);
  } catch {
    return Promise.resolve(fallback);
  }
}

/**
 * After a network change every node's direct candidates get their head start again: the Rust store and transport forget
 * their relay winners (mobile Pen L3-A: no Go transport holds any).
 */
async function forgetAllRelayWinners(): Promise<void> {
  await forgetPenPathsEverywhere({
    rustHints: rustPenDirectHints(),
    rustSocketAdapter: () => resolveRustPenAdapter(),
  });
}

function forgetAllRelayWinnersBounded(maxWaitMs: number = FORGET_RELAY_WINNERS_WAIT_MS): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const bound = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, maxWaitMs);
  });
  const work = forgetAllRelayWinners();
  return Promise.race([work, bound]).finally(() => clearTimeout(timer));
}

/**
 * Wake connections on network path changes, including offline -> same-type reconnects (e.g. WIFI -> offline -> WIFI).
 * Every change goes out through the direct re-race, so each one forgets the relay winners before it sends one
 * "network-changed": a clean type change runs it at once (urgent), rapid flaps fold into debounce + budget,
 * and background changes defer until foreground resume.
 */
const networkPathChanges = Stream.callback<"network-changed">((queue) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      let active = true;
      const tracker = createNetworkPathChangeTracker<Network.NetworkStateType>();
      let reRace: MobileDirectReRace | null = null;
      const networkChanged = (
        info: { readonly transportChanged: boolean; readonly forgotten?: Promise<void> } = { transportChanged: true },
      ) => {
        reportPenGoUse();
        resetPenSocketBackoffOnNetworkChange();
        if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
          mobileSocketGovernor.onNetworkPathChanged();
        }
        if (info.transportChanged) {
          // Tunnel streams opened on the old path are dead on the new one.
          resetPenHttpAfterResume({ startedBeforeMs: Date.now() });
          // After the eviction above (and the forget of the old path's winners, when this change started one): a redial
          // started first could open its stream over a relay tunnel of the old path, or give the old winner's relay
          // its head start.
          void Promise.all([info.forgotten, penTunnelEvictionSettled()]).then(() => {
            if (active) Queue.offerUnsafe(queue, "network-changed");
          });
        } else if (active) {
          // Additive Tailscale on the same healthy online physical transport: wake for direct upgrade without
          // cancelling active HTTP/media transfers or evicting healthy relay tunnels.
          Queue.offerUnsafe(queue, "network-changed");
        }
      };
      const record = (state: Network.NetworkState) => {
        const normalized: MobileDirectReRaceNetworkState = {
          type: String(state.type),
          isConnected: state.isConnected,
        };
        latestObservedNetworkState = normalized;
        const roomState = mapNetworkStateToAccountRoomState(state);
        // In the background the rooms stay paused ("background"): a wifi or cellular state would wake the room socket
        // and its ping ticker until the next background event. Offline and foreground/inactive (Control Center) go through.
        if (roomState !== null && (roomState === "offline" || AppState.currentState !== "background")) {
          syncActiveAccountRoomsNetworkState(roomState);
        }
        const changed = tracker.record(state);
        if (AppState.currentState === "background") {
          if (changed) pendingBackgroundTransportChange = true;
          reRace?.onNetworkState(normalized);
          return;
        }
        if (changed) {
          if (reRace === null) {
            // The re-race is still loading: every transport forgets its relay winners and MagicDNS names here (bounded),
            // the same forget the re-race runs once it exists.
            networkChanged({ transportChanged: true, forgotten: forgetAllRelayWinnersBounded() });
          } else reRace.urgent(normalized);
          return;
        }
        reRace?.onNetworkState(normalized);
      };
      // Part 8 TS-4: VPN and Tailscale changes (which leave expo-network's type as it was) re-race direct against relay,
      // debounced, one at a time and within a budget (directReRace.ts); a clean type change runs it at once above.
      void loadPenShell()
        .then((shell) => {
          if (!active) return;
          reRace = startMobileDirectReRace({
            pen: {
              addNetworkPathListener: (listener) => shell.addNetworkPathListener(listener),
              networkPathSummary: () => nativeCall(() => shell.networkPathSummary(), null),
              localTailnet: () => nativeCall(() => shell.localTailnet(), null),
              forgetRelayWinners: () => forgetAllRelayWinners(),
            },
            network: {
              current: () => Network.getNetworkStateAsync().then((state) => ({ type: String(state.type), isConnected: state.isConnected })),
              // Network events are fed through the single shared listener above (`record`) to avoid 2x IPC.
              listen: () => ({ remove() {} }),
            },
            onForeground: (listener) => listenOn(resumeListeners, listener),
            onRun: (info) => networkChanged(info ?? { transportChanged: true }),
            isBackground: () => AppState.currentState === "background",
            initialNetwork: latestObservedNetworkState,
            timers: { setTimeout: (fn, ms) => setTimeout(fn, ms), clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>) },
            now: Date.now,
          });
          activeDirectReRace = reRace;
        })
        .catch(() => undefined);
      // Seed the current type: the listener reports only changes and would miss the first move.
      void Network.getNetworkStateAsync()
        .then((state) => {
          if (active) {
            tracker.seed(state);
          }
        })
        .catch(() => undefined);
      const subscription = subscribeNetworkState(record);
      return {
        remove: () => {
          active = false;
          subscription.remove();
          if (activeDirectReRace === reRace) {
            activeDirectReRace = null;
          }
          reRace?.dispose();
          reRace = null;
        },
      };
    }),
    (subscription) => Effect.sync(() => subscription.remove()),
  ).pipe(Effect.asVoid),
);

const wakeupChanges = Stream.mergeAll(
    [
      Stream.callback<"application-active-probe" | "application-active-long" | "background">((queue) =>
        Effect.acquireRelease(
          Effect.sync(() => {
            setMobileFleetHidden(AppState.currentState !== "active");
            let backgroundedAtMs = AppState.currentState === "background" ? Date.now() : null;
            let inactiveAtMs = AppState.currentState === "inactive" ? Date.now() : null;
            let foregroundHandoff = isForegroundHandoffActive();
            let wakeWatchTimer: ReturnType<typeof setInterval> | null = null;
            let lastActiveTickMs = Date.now();
            let open = true;
            /** Moves on every return to the background: a foreground wake still waiting on eviction is then stale. */
            let backgroundTransitions = 0;
            /**
             * Tells the connections about a wake once the tunnel eviction this wake started has settled (bounded by
             * PEN_TUNNEL_EVICTION_WAIT_MS). Their probes, resume-race replacements and redials dial Pen streams over
             * the relay's multiplexed tunnels; one dialed before the eviction could ride a tunnel that died in the
             * suspension and hang until its open timeout.
             */
            const offerAfterEviction = (wakeup: "application-active-probe" | "application-active-long") => {
              const transition = backgroundTransitions;
              void penTunnelEvictionSettled().then(() => {
                if (open && transition === backgroundTransitions) Queue.offerUnsafe(queue, wakeup);
              });
            };
            const offerAfterBackgroundRoam = (wakeup: "application-active-probe" | "application-active-long") => {
              const transition = backgroundTransitions;
              void Promise.all([
                forgetAllRelayWinnersBounded(PEN_TUNNEL_EVICTION_WAIT_MS),
                penTunnelEvictionSettled(),
              ]).then(() => {
                if (open && transition === backgroundTransitions) Queue.offerUnsafe(queue, wakeup);
              });
            };

            const stopWakeWatch = () => {
              if (wakeWatchTimer !== null) {
                clearInterval(wakeWatchTimer);
                wakeWatchTimer = null;
              }
            };

            const startWakeWatch = () => {
              stopWakeWatch();
              lastActiveTickMs = Date.now();
              wakeWatchTimer = setInterval(() => {
                const nowMs = Date.now();
                const previousTickMs = lastActiveTickMs;
                lastActiveTickMs = nowMs;
                if (detectForegroundClockJump(previousTickMs, nowMs) && !isForegroundHandoffActive()) {
                  resetPenSocketBackoffOnNetworkChange();
                  resetPenHttpAfterResume({ startedBeforeMs: previousTickMs });
                  syncActiveAccountRoomsNetworkState("foreground");
                  notifySleepWakeListeners(nowMs);
                  offerAfterEviction("application-active-long");
                }
              }, FOREGROUND_WAKE_WATCH_INTERVAL_MS);
            };

            if (AppState.currentState === "active") {
              startWakeWatch();
            }

            const subscription = subscribeAppState((state) => {
              // Brief iOS "inactive" peeks (Control Center, Face ID, app switcher) must not demote
              // all N fleet machines to summary and re-elevate them milliseconds later.
              if (state === "background") {
                setMobileFleetHidden(true);
              } else if (state === "active") {
                setMobileFleetHidden(false);
              }
              if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
                mobileSocketGovernor.onAppStateChange(
                  state === "active" ? "active" : state === "inactive" ? "inactive" : "background",
                );
              }
              if (state !== "active") {
                notifyPenTransportAppBackgrounded();
                stopWakeWatch();
                flushGoat2CursorPersistenceSync();
              }
              if (state === "background") {
                backgroundedAtMs = Date.now();
                inactiveAtMs = null;
                foregroundHandoff = isForegroundHandoffActive();
                syncActiveAccountRoomsNetworkState("background");
                // Every machine's redial timers and health checks wait for the return (sockets stay open). A foreground
                // wake still waiting on tunnel eviction from before is dropped, so it cannot undo this.
                backgroundTransitions += 1;
                Queue.offerUnsafe(queue, "background");
                return;
              }
              if (state === "inactive") {
                if (backgroundedAtMs === null && inactiveAtMs === null) {
                  inactiveAtMs = Date.now();
                }
                return;
              }
              if (state === "active") {
                notifyPenTransportAppForegrounded();
                const nowMs = Date.now();
                const handoff = foregroundHandoff || isForegroundHandoffActive();
                const wakeup = mobileApplicationActiveWakeup(backgroundedAtMs, nowMs, handoff);
                const longInactive =
                  backgroundedAtMs === null &&
                  inactiveAtMs !== null &&
                  !handoff &&
                  detectForegroundClockJump(inactiveAtMs, nowMs);
                const briefInactive = backgroundedAtMs === null && inactiveAtMs !== null && !longInactive;
                if (briefInactive) {
                  // Brief active -> inactive -> active (Control Center, Face ID, app switcher peek):
                  // skip resume listeners, account-room foreground churn, and tunnel eviction.
                  inactiveAtMs = null;
                  foregroundHandoff = false;
                  startWakeWatch();
                  return;
                }
                syncActiveAccountRoomsNetworkState("foreground");
                const hadBgTransportChange = pendingBackgroundTransportChange;
                pendingBackgroundTransportChange = false;
                if (hadBgTransportChange) {
                  // Network interface changed while backgrounded: reset backoff, cancel stale HTTP GETs,
                  // forget relay winners, and sync directReRace baseline so one resume wakeup handles it
                  // without a duplicate network-changed 1.5 s later.
                  resetPenSocketBackoffOnNetworkChange();
                  if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
                    mobileSocketGovernor.onNetworkPathChanged();
                  }
                  resetPenHttpAfterResume({ startedBeforeMs: nowMs });
                  activeDirectReRace?.syncBaseline(latestObservedNetworkState ?? undefined);
                  const resumeWakeup =
                    wakeup ?? (longInactive ? "application-active-long" : "application-active-probe");
                  offerAfterBackgroundRoam(resumeWakeup);
                } else {
                  notifyResumeListeners(nowMs);
                  if (wakeup === "application-active-long" && backgroundedAtMs !== null) {
                    // Streams open across a long suspension are usually dead; retry them now.
                    resetPenHttpAfterResume({ startedBeforeMs: backgroundedAtMs });
                    offerAfterEviction(wakeup);
                  } else if (wakeup === "application-active-probe") {
                    if (!handoff) {
                      // Retire idle pooled tunnels cleanly after short sleep without cancelling active transfers.
                      void evictNativePenTunnelSessions();
                    }
                    offerAfterEviction(wakeup);
                  } else if (longInactive && inactiveAtMs !== null) {
                    // Screen-lock / Doze suspension that returned inactive -> active without emitting background.
                    resetPenSocketBackoffOnNetworkChange();
                    resetPenHttpAfterResume({ startedBeforeMs: inactiveAtMs });
                    offerAfterEviction("application-active-long");
                  }
                }
                backgroundedAtMs = null;
                inactiveAtMs = null;
                foregroundHandoff = false;
                startWakeWatch();
              }
            });

            // Android sends no "inactive": persist the cursors on blur (Recents, the notification shade) too.
            const removeBlur = subscribeAndroidBlur(AppState, Platform.OS, flushGoat2CursorPersistenceSync);

            return {
              remove: () => {
                open = false;
                stopWakeWatch();
                subscription.remove();
                removeBlur();
              },
            };
          }),
          (subscription) => Effect.sync(() => subscription.remove()),
        ).pipe(Effect.asVoid),
      ),
      managedRelayAccountChanges(appAtomRegistry).pipe(
        Stream.map(() => "credentials-changed" as const),
      ),
      networkPathChanges,
    ],
    { concurrency: "unbounded" },
);

export const layerWakeups = Layer.effect(
  Wakeups.ConnectionWakeups,
  shareChanges(wakeupChanges).pipe(Effect.map((changes) => Wakeups.ConnectionWakeups.of({ changes }))),
);

const layerCapabilities = Layer.effectContext(
  Effect.gen(function* () {
    const storage = yield* MobileStorage.MobileStorage;
    return Context.make(
      ClientCapabilities.CloudSession,
      makeMobileCloudSession(() => appAtomRegistry.get(managedRelaySessionAtom)),
    ).pipe(
      Context.add(Goat2MachineIdentity, mobileGoat2MachineIdentity),
      Context.add(ClientCapabilities.Goat2PenSocket, {
        open: (target, options) => createMobilePenSocket(target, penSocketOpenOptions(options)),
        directCandidates: penDirectCandidates,
      }),
      Context.add(
        ClientCapabilities.PrimaryEnvironmentAuth,
        ClientCapabilities.PrimaryEnvironmentAuth.of({
          bearerToken: Effect.succeed(Option.none()),
        }),
      ),
      Context.add(ClientCapabilities.AnalyticsDevice, {
        id: storage.loadOrCreateAnalyticsDeviceId.pipe(Effect.option),
      }),
      Context.add(
        ClientCapabilities.RelayDeviceIdentity,
        ClientCapabilities.RelayDeviceIdentity.of({
          deviceId: storage.loadOrCreateAgentAwarenessDeviceId.pipe(
            Effect.mapError(
              (cause) =>
                new ConnectionTransientError({
                  reason: "remote-unavailable",
                  detail: `Could not load the mobile device identity: ${String(cause)}`,
                }),
            ),
            Effect.map(Option.some),
          ),
        }),
      ),
      Context.add(
        ClientCapabilities.ClientPresentation,
        ClientCapabilities.ClientPresentation.of({
          metadata: authClientMetadata(Constants.expoConfig?.version),
        }),
      ),
      Context.add(
        ClientCapabilities.SshEnvironmentGateway,
        ClientCapabilities.SshEnvironmentGateway.of({
          provision: () =>
            Effect.fail(
              new ConnectionBlockedError({
                reason: "unsupported",
                detail: "SSH environments are only available in the desktop app.",
              }),
            ),
          prepare: () =>
            Effect.fail(
              new ConnectionBlockedError({
                reason: "unsupported",
                detail: "SSH environments are only available in the desktop app.",
              }),
            ),
          disconnect: () => Effect.void,
        }),
      ),
    );
  }),
);

const layerPlatformConnectionSource = Layer.succeed(
  PlatformConnectionSource.PlatformConnectionSource,
  PlatformConnectionSource.PlatformConnectionSource.of({
    registrations: Stream.empty,
  }),
);

const layerProvidedConnectionStorage = ConnectionStorage.layer.pipe(Layer.provide(Runtime.layer));
const layerProvidedCapabilities = layerCapabilities.pipe(Layer.provide(Runtime.layer));

type ConnectionPlatformLayerSource =
  | typeof layerProvidedConnectionStorage
  | typeof Runtime.layer
  | typeof layerConnectivity
  | typeof layerWakeups
  | typeof layerProvidedCapabilities
  | typeof layerPlatformConnectionSource
  | typeof layerEnvironmentOwnedDataCleanup;

export const layer: Layer.Layer<
  Layer.Success<ConnectionPlatformLayerSource>,
  Layer.Error<ConnectionPlatformLayerSource>,
  Layer.Services<ConnectionPlatformLayerSource>
> = Layer.mergeAll(
  layerProvidedConnectionStorage,
  Runtime.layer,
  layerConnectivity,
  layerWakeups,
  layerProvidedCapabilities,
  layerPlatformConnectionSource,
  layerEnvironmentOwnedDataCleanup,
);
