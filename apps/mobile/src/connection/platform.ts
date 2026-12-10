import { Goat2MachineIdentity } from "@goat/client-runtime/goat2/machine-identity";
import { setMobileFleetHidden } from "@goat/client-runtime/goat2/fleet-interest";
import { mobileGoat2MachineIdentity } from "./goat2Session";
import { makeMobileCloudSession } from "./cloud-session";
import { ClientCapabilities, PlatformConnectionSource } from "@goat/client-runtime/platform";
import { PenSocket, resetPenSocketBackoffOnNetworkChange } from "./penSocket";
import {
  ConnectionBlockedError,
  ConnectionTransientError,
  Connectivity,
  Wakeups,
} from "@goat/client-runtime/connection";
import { managedRelayAccountChanges, managedRelaySessionAtom } from "@goat/client-runtime/relay";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import Constants from "expo-constants";
import * as Network from "expo-network";
import { AppState } from "react-native";

import { isForegroundHandoffActive } from "../lib/foreground-handoff";
import { authClientMetadata } from "../lib/authClientMetadata";
import * as Runtime from "../lib/runtime";
import * as MobileStorage from "../persistence/mobile-storage";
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
import { evictNativePenTunnelSessions, resetPenHttpAfterResume } from "./penHttpTunnel";
import { startMobileDirectReRace } from "./directReRace";

export interface MobilePenSocketTarget {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly direct?: ReadonlyArray<string>;
  readonly phoneKeyRef: string;
}

export interface CreateMobilePenSocketOptions {
  readonly capEnabled?: boolean;
  readonly governor?: MobileSocketGovernor;
  readonly loadNoiseKey?: (phoneKeyRef: string) => Promise<string>;
  /** A resume-race replacement: the governor lets it wait beside the resumed socket. */
  readonly racing?: boolean;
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
  const loadNoiseKey =
    options.loadNoiseKey ??
    (async (phoneKeyRef: string) => {
      const secureStore = await import("expo-secure-store");
      const key = await secureStore.getItemAsync(phoneKeyRef);
      if (key === null) throw new Error("Phone Pen identity is unavailable");
      return key;
    });
  return new PenSocket({
    nodeId: target.nodeId,
    noisePub: target.noisePub,
    relays: [...target.relays],
    ...(target.direct !== undefined && target.direct.length > 0 ? { direct: [...target.direct] } : {}),
    ...(governor !== undefined ? { governor } : {}),
    ...(options.racing === true ? { racing: true } : {}),
    loadNoiseKey: () => loadNoiseKey(target.phoneKeyRef),
  });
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

export const layerConnectivity = Connectivity.layer({
  status: Effect.tryPromise({
    try: () => Network.getNetworkStateAsync(),
    catch: () => undefined,
  }).pipe(
    Effect.match({
      onFailure: () => "unknown" as const,
      onSuccess: networkStatus,
    }),
  ),
  changes: Stream.callback((queue) =>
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
  ),
});

let accountRoomStateSyncQueue: Promise<void> = Promise.resolve();

/** The Pen native module, loaded once on first use (account rooms, the direct re-race). */
let penNativeModule: Promise<typeof import("@goat/mobile-pen-native")> | undefined;
const loadPenNative = () => {
  penNativeModule ??= import("@goat/mobile-pen-native");
  penNativeModule.catch(() => {
    penNativeModule = undefined;
  });
  return penNativeModule;
};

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

/** Wake connections on network path changes, including offline -> same-type reconnects (e.g. WIFI -> offline -> WIFI). */
const networkPathChanges = Stream.callback<"network-changed">((queue) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      let active = true;
      const tracker = createNetworkPathChangeTracker<Network.NetworkStateType>();
      const networkChanged = () => {
        resetPenSocketBackoffOnNetworkChange();
        // Tunnel streams opened on the old path are dead on the new one.
        resetPenHttpAfterResume({ startedBeforeMs: Date.now() });
        if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
          mobileSocketGovernor.onNetworkPathChanged();
        }
        Queue.offerUnsafe(queue, "network-changed");
      };
      const record = (state: Network.NetworkState) => {
        const roomState = mapNetworkStateToAccountRoomState(state);
        if (roomState !== null) {
          syncActiveAccountRoomsNetworkState(roomState);
        }
        if (tracker.record(state)) {
          networkChanged();
        }
      };
      // Part 8 TS-4: VPN and Tailscale changes (which leave expo-network's type as it was) re-race direct against relay,
      // debounced, one at a time and within a budget (directReRace.ts); a type change still wakes at once above.
      let reRace: { dispose(): void } | null = null;
      void loadPenNative()
        .then((Pen) => {
          if (!active) return;
          reRace = startMobileDirectReRace({
            pen: {
              addNetworkPathListener: (listener) => Pen.addNetworkPathListener(listener),
              networkPathSummary: () => nativeCall(() => Pen.networkPathSummary(), null),
              localTailnet: () => nativeCall(() => Pen.localTailnet(), null),
              forgetRelayWinners: () => nativeCall(() => Pen.forgetRelayWinners(), undefined),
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

export const layerWakeups = Wakeups.layer({
  changes: Stream.mergeAll(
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
                  Queue.offerUnsafe(queue, "application-active-long");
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
                const nowMs = Date.now();
                notifyResumeListeners(nowMs);
                syncActiveAccountRoomsNetworkState("foreground");
                const handoff = foregroundHandoff || isForegroundHandoffActive();
                const wakeup = mobileApplicationActiveWakeup(backgroundedAtMs, nowMs, handoff);
                if (wakeup === "application-active-long" && backgroundedAtMs !== null) {
                  // Streams open across a long suspension are usually dead; retry them now.
                  resetPenHttpAfterResume({ startedBeforeMs: backgroundedAtMs });
                  Queue.offerUnsafe(queue, wakeup);
                } else if (wakeup === "application-active-probe") {
                  if (!handoff) {
                    // Retire idle pooled tunnels cleanly after short sleep without cancelling active transfers.
                    evictNativePenTunnelSessions();
                  }
                  Queue.offerUnsafe(queue, wakeup);
                } else if (
                  backgroundedAtMs === null &&
                  inactiveAtMs !== null &&
                  !handoff &&
                  detectForegroundClockJump(inactiveAtMs, nowMs)
                ) {
                  // Screen-lock / Doze suspension that returned inactive -> active without emitting background.
                  resetPenSocketBackoffOnNetworkChange();
                  resetPenHttpAfterResume({ startedBeforeMs: inactiveAtMs });
                  Queue.offerUnsafe(queue, "application-active-long");
                }
                backgroundedAtMs = null;
                inactiveAtMs = null;
                foregroundHandoff = false;
                startWakeWatch();
              }
            });

            return {
              remove: () => {
                stopWakeWatch();
                subscription.remove();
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
  ),
});

const layerCapabilities = Layer.effectContext(
  Effect.gen(function* () {
    const storage = yield* MobileStorage.MobileStorage;
    return Context.make(
      ClientCapabilities.CloudSession,
      makeMobileCloudSession(() => appAtomRegistry.get(managedRelaySessionAtom)),
    ).pipe(
      Context.add(Goat2MachineIdentity, mobileGoat2MachineIdentity),
      Context.add(ClientCapabilities.Goat2PenSocket, {
        open: (target, options) =>
          createMobilePenSocket(target, options?.replacement === true ? { racing: true } : {}),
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
