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
import { mobileApplicationActiveWakeup } from "./app-state-wakeups";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  mobileSocketGovernor,
} from "./governor-instance";
import { flushGoat2CursorPersistenceSync } from "./cursor-persistence";
import type { MobileSocketGovernor } from "./mobile-socket-governor";
import * as ConnectionStorage from "./storage";
import { layerEnvironmentOwnedDataCleanup } from "./environment-owned-data-cleanup";
import { resetPenHttpAfterResume } from "./penHttpTunnel";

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

const layerConnectivity = Connectivity.layer({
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
        const appStateSubscription = AppState.addEventListener("change", (state) => {
          if (state !== "active") {
            return;
          }
          void Network.getNetworkStateAsync()
            .then((current) => {
              if (active) {
                Queue.offerUnsafe(queue, networkStatus(current));
              }
            })
            .catch(() => undefined);
        });
        return {
          close: () => {
            active = false;
            networkSubscription.remove();
            appStateSubscription.remove();
          },
        };
      }),
      ({ close }) => Effect.sync(close),
    ).pipe(Effect.asVoid),
  ),
});

/** Wake connections on network path changes; online/offline misses Wi-Fi-to-cellular moves. */
const networkPathChanges = Stream.callback<"network-changed">((queue) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      let active = true;
      let previous: Network.NetworkStateType | undefined;
      const record = (state: Network.NetworkState) => {
        const type = state.isConnected === true ? state.type : undefined;
        if (previous !== undefined && type !== undefined && type !== previous) {
          resetPenSocketBackoffOnNetworkChange();
          // Tunnel streams opened on the old path are dead on the new one.
          resetPenHttpAfterResume({ startedBeforeMs: Date.now() });
          if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
            mobileSocketGovernor.onNetworkPathChanged();
          }
          Queue.offerUnsafe(queue, "network-changed");
        }
        previous = type ?? previous;
      };
      // Seed the current type: the listener reports only changes and would miss the first move.
      void Network.getNetworkStateAsync()
        .then((state) => {
          if (active && previous === undefined && state.isConnected === true) {
            previous = state.type;
          }
        })
        .catch(() => undefined);
      const subscription = Network.addNetworkStateListener(record);
      return {
        remove: () => {
          active = false;
          subscription.remove();
        },
      };
    }),
    (subscription) => Effect.sync(() => subscription.remove()),
  ).pipe(Effect.asVoid),
);

const layerWakeups = Wakeups.layer({
  changes: Stream.mergeAll(
    [
      Stream.callback<"application-active-probe" | "application-active-long">((queue) =>
        Effect.acquireRelease(
          Effect.sync(() => {
            setMobileFleetHidden(AppState.currentState !== "active");
            let backgroundedAtMs = AppState.currentState === "background" ? Date.now() : null;
            let foregroundHandoff = isForegroundHandoffActive();
            return AppState.addEventListener("change", (state) => {
              setMobileFleetHidden(state !== "active");
              if (MOBILE_HYBRID_SOCKET_CAP_ENABLED) {
                mobileSocketGovernor.onAppStateChange(state === "active" ? "active" : "background");
              }
              if (state !== "active") {
                flushGoat2CursorPersistenceSync();
              }
              if (state === "background") {
                backgroundedAtMs = Date.now();
                foregroundHandoff = isForegroundHandoffActive();
                return;
              }
              if (state === "active") {
                const wakeup = mobileApplicationActiveWakeup(
                  backgroundedAtMs,
                  Date.now(),
                  foregroundHandoff || isForegroundHandoffActive(),
                );
                if (wakeup === "application-active-long" && backgroundedAtMs !== null) {
                  // Streams open across a long suspension are usually dead; retry them now.
                  resetPenHttpAfterResume({ startedBeforeMs: backgroundedAtMs });
                }
                if (wakeup !== null) Queue.offerUnsafe(queue, wakeup);
                backgroundedAtMs = null;
                foregroundHandoff = false;
              }
            });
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
