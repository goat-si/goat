import { Goat2MachineIdentity } from "./goat2RuntimeBridge";
import { setMobileFleetHidden } from "@goat2/client/fleet-interest";
import { mobileGoat2MachineIdentity } from "./goat2Session";
import { makeMobileCloudSession } from "./cloud-session";
import { ClientCapabilities, PlatformConnectionSource } from "@goat2/client-runtime/platform";
import { attachMobileClientCore } from "./client-core";
import { PenSocket, resetPenSocketBackoffOnNetworkChange } from "./penSocket";
import { resolveRustPenAdapter } from "./penTransportBridge";
import { notifyPenTransportAppBackgrounded, notifyPenTransportAppForegrounded, penTransportLaunch } from "./penTransportSwitch";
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
import { loadPenNative } from "../native/lazyNativeModules";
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
  evictNativePenTunnelSessions,
  penTunnelEvictionSettled,
  resetPenHttpAfterResume,
} from "./penHttpTunnel";
import { offlineRevocation as appOfflineRevocation, type OfflineRevocation } from "./offlineRevocation";
import { startMobileDirectReRace, type MobileDirectReRace } from "./directReRace";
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
  void loadPenNative()
    .then((Pen) => {
      if (!active || typeof Pen.addBackgroundQuiesceListener !== "function") return;
      subscription = Pen.addBackgroundQuiesceListener(() => listener());
    })
    .catch(() => undefined);
  return () => {
    active = false;
    subscription?.remove();
    subscription = null;
  };
}

/**
 * Emits each time LAN discovery resolves a new direct address for the node (debounced natively); a lease on a
 * relay then runs its upgrade probe soon. Silent on a native build without the event.
 */
export function penDirectCandidates(nodeId: string): Stream.Stream<void> {
  return Stream.callback<void>((queue) =>
    Effect.acquireRelease(
      Effect.sync(() => {
        let active = true;
        let subscription: { remove(): void } | null = null;
        void loadPenNative()
          .then((Pen) => {
            if (!active || typeof Pen.addLanCandidateListener !== "function") return;
            subscription = Pen.addLanCandidateListener((event) => {
              if (event.nodeId === nodeId) Queue.offerUnsafe(queue, undefined);
            });
          })
          .catch(() => undefined);
        return () => {
          active = false;
          subscription?.remove();
          subscription = null;
        };
      }),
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
  for (const listener of [...resumeListeners]) listener();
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
        const networkSubscription = Network.addNetworkStateListener((state) => {
          Queue.offerUnsafe(queue, networkStatus(state));
        });
        const refresh = () => {
          void Network.getNetworkStateAsync()
            .then((current) => {
              if (active) {
                Queue.offerUnsafe(queue, networkStatus(current));
              }
            })
            .catch(() => undefined);
        };
        const appStateSubscription = AppState.addEventListener("change", (state) => {
          if (state === "active") refresh();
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

let accountRoomStateSyncQueue: Promise<void> = Promise.resolve();

function syncActiveAccountRoomsNetworkState(state: MobileAccountRoomNetworkState): void {
  accountRoomStateSyncQueue = accountRoomStateSyncQueue
    .then(() => loadPenNative())
    .then((Pen) =>
      typeof Pen.updateActiveAccountRoomsNetworkState === "function"
        ? Pen.updateActiveAccountRoomsNetworkState(state)
        : undefined,
    )
    .catch(() => undefined);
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
 * Wake connections on network path changes, including offline -> same-type reconnects (e.g. WIFI -> offline -> WIFI).
 * Every change goes out through the direct re-race, so each one forgets the relay winners before it sends one
 * "network-changed": a type change runs it at once (urgent), a VPN or Tailscale change after its debounce.
 */
const networkPathChanges = Stream.callback<"network-changed">((queue) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      let active = true;
      const tracker = createNetworkPathChangeTracker<Network.NetworkStateType>();
      let reRace: MobileDirectReRace | null = null;
      const networkChanged = () => {
        resetPenSocketBackoffOnNetworkChange();
        // Tunnel streams opened on the old path are dead on the new one.
        resetPenHttpAfterResume({ startedBeforeMs: Date.now() });
        if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
          mobileSocketGovernor.onNetworkPathChanged();
        }
        // After the eviction above: a redial started first could open its stream over a relay tunnel of the old path.
        void penTunnelEvictionSettled().then(() => {
          if (active) Queue.offerUnsafe(queue, "network-changed");
        });
      };
      const record = (state: Network.NetworkState) => {
        const roomState = mapNetworkStateToAccountRoomState(state);
        // In the background the rooms stay paused ("background"): a wifi or cellular state would wake the room socket
        // and its ping ticker until the next background event. Offline still goes through; the return to the
        // foreground sends "foreground".
        if (roomState !== null && (roomState === "offline" || AppState.currentState === "active")) {
          syncActiveAccountRoomsNetworkState(roomState);
        }
        if (tracker.record(state)) {
          // Before the native module loaded (or without it) nothing holds relay winners yet: wake at once.
          if (reRace === null) networkChanged();
          else reRace.urgent();
        }
      };
      // Part 8 TS-4: VPN and Tailscale changes (which leave expo-network's type as it was) re-race direct against relay,
      // debounced, one at a time and within a budget (directReRace.ts); a type change runs it at once above.
      void loadPenNative()
        .then((Pen) => {
          if (!active) return;
          reRace = startMobileDirectReRace({
            pen: {
              addNetworkPathListener: (listener) => Pen.addNetworkPathListener(listener),
              networkPathSummary: () => nativeCall(() => Pen.networkPathSummary(), null),
              localTailnet: () => nativeCall(() => Pen.localTailnet(), null),
              forgetRelayWinners: async () => {
                await nativeCall(() => Pen.forgetRelayWinners(), undefined);
                if (penTransportLaunch().effectiveBackend === "rust") {
                  await nativeCall(
                    async () => {
                      await (await resolveRustPenAdapter())?.forgetRelayWinners();
                    },
                    undefined,
                  );
                }
              },
            },
            network: {
              current: () => Network.getNetworkStateAsync().then((state) => ({ type: String(state.type), isConnected: state.isConnected })),
              listen: (listener) => Network.addNetworkStateListener((state) => listener({ type: String(state.type), isConnected: state.isConnected })),
            },
            onForeground: (listener) => listenOn(resumeListeners, listener),
            onRun: networkChanged,
            timers: { setTimeout: (fn, ms) => setTimeout(fn, ms), clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>) },
            now: Date.now,
          });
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
      const subscription = Network.addNetworkStateListener(record);
      return {
        remove: () => {
          active = false;
          subscription.remove();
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
      Stream.callback<"application-active-probe" | "application-active-long">((queue) =>
        Effect.acquireRelease(
          Effect.sync(() => {
            setMobileFleetHidden(AppState.currentState !== "active");
            let backgroundedAtMs = AppState.currentState === "background" ? Date.now() : null;
            let inactiveAtMs = AppState.currentState === "inactive" ? Date.now() : null;
            let foregroundHandoff = isForegroundHandoffActive();
            let wakeWatchTimer: ReturnType<typeof setInterval> | null = null;
            let lastActiveTickMs = Date.now();
            let open = true;
            /**
             * Tells the connections about a wake once the tunnel eviction this wake started has settled (bounded by
             * PEN_TUNNEL_EVICTION_WAIT_MS). Their probes, resume-race replacements and redials dial Pen streams over
             * the relay's multiplexed tunnels; one dialed before the eviction could ride a tunnel that died in the
             * suspension and hang until its open timeout.
             */
            const offerAfterEviction = (wakeup: "application-active-probe" | "application-active-long") => {
              void penTunnelEvictionSettled().then(() => {
                if (open) Queue.offerUnsafe(queue, wakeup);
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

            const subscription = AppState.addEventListener("change", (state) => {
              setMobileFleetHidden(state !== "active");
              if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
                mobileSocketGovernor.onAppStateChange(state === "active" ? "active" : "background");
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
                return;
              }
              if (state === "inactive") {
                if (inactiveAtMs === null) {
                  inactiveAtMs = Date.now();
                }
                return;
              }
              if (state === "active") {
                notifyPenTransportAppForegrounded();
                const nowMs = Date.now();
                notifyResumeListeners(nowMs);
                syncActiveAccountRoomsNetworkState("foreground");
                const handoff = foregroundHandoff || isForegroundHandoffActive();
                const wakeup = mobileApplicationActiveWakeup(backgroundedAtMs, nowMs, handoff);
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
                } else if (
                  backgroundedAtMs === null &&
                  inactiveAtMs !== null &&
                  !handoff &&
                  detectForegroundClockJump(inactiveAtMs, nowMs)
                ) {
                  // Screen-lock / Doze suspension that returned inactive -> active without emitting background.
                  resetPenSocketBackoffOnNetworkChange();
                  resetPenHttpAfterResume({ startedBeforeMs: inactiveAtMs });
                  offerAfterEviction("application-active-long");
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
