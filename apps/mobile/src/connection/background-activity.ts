import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { EnvironmentRpcSubscriptionObserver, request } from "@goat2/client-runtime/rpc";
import {
  type BackgroundScope,
  type ClientActivityReportInput,
  type EnvironmentId,
  WS_METHODS,
} from "@goat2/contracts";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Latch from "effect/Latch";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AppState } from "react-native";

import * as MobileStorage from "../persistence/mobile-storage";
import {
  observeMobileBackgroundActivitySubscription,
  retainedMobileBackgroundScopes,
} from "./background-activity-scopes";
import {
  isLowPowerModeEnabled,
  resolveBatteryErgonomicsPolicy,
  sharedWidgetPresenceGate,
  subscribeLowPowerMode,
  subscribeNativeBackgroundQuiesce,
  type BatteryErgonomicsPolicy,
} from "./background-ergonomics";
import { mobileSocketGovernor } from "./governor-instance";

// Shorter than lease TTL so an unanswered presence report cannot stall subsequent transitions.
const REPORT_TIMEOUT_MS = 15_000;
const LEASE_TTL_MS = 45_000;
const BASELINE_SCOPES: ReadonlyArray<BackgroundScope> = [{ type: "provider-status" }];

function normalizeAppState(
  state: string | null | undefined,
): NonNullable<ClientActivityReportInput["appState"]> {
  if (state === "active" || state === "inactive" || state === "background") return state;
  return "unknown";
}

// Control Center, alerts, and the app switcher leave the app on screen as `inactive`.
function isForeground(state: string | null | undefined): boolean {
  return state === "active" || state === "inactive";
}

/**
 * Resolves the active battery/ergonomics policy for the current app state and iOS Low Power Mode.
 */
export function currentMobileBackgroundErgonomicsPolicy(
  state: string | null | undefined = AppState.currentState,
  lowPowerMode: boolean = isLowPowerModeEnabled(),
): BatteryErgonomicsPolicy {
  return resolveBatteryErgonomicsPolicy({
    lowPowerMode,
    appState: normalizeAppState(state),
  });
}

export interface PresenceCandidateEntry {
  readonly enabled?: boolean;
  readonly unsupportedReason?: string;
  readonly target?: { readonly _tag?: string };
  readonly supportsClientActivityReport?: boolean;
}

/**
 * Pen sessions do not implement `server.reportClientActivity` and reject it on the wire;
 * skip them unless explicitly marked supported.
 */
export function supportsClientActivityReport(entry: PresenceCandidateEntry | undefined): boolean {
  if (entry === undefined || entry.unsupportedReason !== undefined) return false;
  if (entry.supportsClientActivityReport !== undefined) {
    return entry.supportsClientActivityReport;
  }
  return entry.target?._tag !== "Goat2PenConnectionTarget";
}

/**
 * Selects Socket #1 (primary/home active environment) for presence reporting so
 * mobile never broadcasts N-way presence RPCs across 30 registered environments
 * and skips transports that do not support `server.reportClientActivity`.
 */
export function selectPrimaryPresenceEnvironmentId(
  entries: ReadonlyMap<EnvironmentId, PresenceCandidateEntry>,
  preferredEnvironmentId?: EnvironmentId | null,
): EnvironmentId | null {
  if (preferredEnvironmentId != null && entries.has(preferredEnvironmentId)) {
    const preferred = entries.get(preferredEnvironmentId);
    if (preferred?.enabled !== false && supportsClientActivityReport(preferred)) {
      return preferredEnvironmentId;
    }
  }
  for (const [environmentId, entry] of entries) {
    if (entry?.enabled !== false && supportsClientActivityReport(entry)) return environmentId;
  }
  return null;
}

export const layerObserver = Layer.succeed(
  EnvironmentRpcSubscriptionObserver,
  EnvironmentRpcSubscriptionObserver.of({
    observe: observeMobileBackgroundActivitySubscription,
  }),
);

/**
 * Emits foreground/away presence once on `AppState` transition over Socket #1
 * (active primary/home environment). Periodic 25s N-way activity polling is
 * intentionally absent to preserve cellular RRC battery life at N = 30.
 */
export const layerReporter = Layer.effectDiscard(
  Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    const storage = yield* MobileStorage.MobileStorage;
    const loadClientId = yield* storage.loadOrCreateAgentAwarenessDeviceId.pipe(
      Effect.map((deviceId) => `mobile-${deviceId}`),
      Effect.orElseSucceed(() => "ephemeral-mobile-client"),
      Effect.cached,
    );
    const transitionQueue = yield* Queue.sliding<Latch.Latch>(1);
    let transition = Latch.makeUnsafe();
    const requestTransitionReport = () => {
      const previous = transition;
      transition = Latch.makeUnsafe();
      previous.openUnsafe();
      Queue.offerUnsafe(transitionQueue, transition);
    };
    let appState: string | null | undefined = AppState.currentState;
    let primary: { environmentId: EnvironmentId; lastReportedForeground: boolean | null } | null = null;
    const currentTarget = Effect.gen(function* () {
      if ((yield* SubscriptionRef.get(registry.networkStatus)) === "offline") return null;
      return selectPrimaryPresenceEnvironmentId(yield* SubscriptionRef.get(registry.entries));
    });
    const currentEntry = (environmentId: EnvironmentId) =>
      SubscriptionRef.get(registry.entries).pipe(Effect.map((entries) => entries.get(environmentId)));
    // Reinstalling an entry closes its supervisor and publishes the new entry before the new
    // supervisor exists (EnvironmentRegistry `installEntryLocked`), so an entry change is the signal
    // that a session wait may be watching a supervisor that will never publish one.
    const entryReplaced = (environmentId: EnvironmentId, entry: unknown) =>
      SubscriptionRef.changes(registry.entries).pipe(
        Stream.filter((entries) => entries.get(environmentId) !== entry),
        Stream.runHead,
        Effect.flatMap(Option.match({ onNone: () => Effect.never, onSome: () => Effect.void })),
      );

    const reportPresence = (requested: Latch.Latch) =>
      Effect.gen(function* () {
        const target = primary;
        const foreground = isForeground(appState);
        if (target === null || target.lastReportedForeground === foreground) return;
        const primaryEnvId = target.environmentId;
        if ((yield* currentTarget) !== primaryEnvId || requested !== transition) return;
        // Keychain can outlive a transition. Leave its replacement to the same debounce queue.
        const clientId = yield* loadClientId;
        if ((yield* currentTarget) !== primaryEnvId || requested !== transition) return;
        // Returns true only when the registry replaced this environment's supervisor while the
        // report waited for its session; the caller then asks the registry for the new one.
        const sendOnCurrentSupervisor = (entry: unknown) =>
          registry.run(
            primaryEnvId,
            Effect.gen(function* () {
              const supervisor = yield* Effect.serviceOption(
                EnvironmentSupervisor.EnvironmentSupervisor,
              );
              if (Option.isSome(supervisor)) {
                if (supervisor.value.target._tag === "Goat2PenConnectionTarget") return false;
                // request() fails immediately without a session. Observe this supervisor within
                // the report deadline, releasing the wait on any newer transition or replacement.
                const session = supervisor.value.session;
                if (Option.isNone(yield* SubscriptionRef.get(session))) {
                  const ready = yield* SubscriptionRef.changes(session).pipe(
                    Stream.filter(Option.isSome),
                    Stream.interruptWhen(
                      Effect.raceFirst(requested.await, entryReplaced(primaryEnvId, entry)),
                    ),
                    Stream.runHead,
                  );
                  if (Option.isNone(ready)) {
                    return requested === transition && (yield* currentEntry(primaryEnvId)) !== entry;
                  }
                }
              }
              // The primary or app state can change while acquiring or waiting for the supervisor.
              const observedAtMs = yield* Clock.currentTimeMillis;
              if ((yield* currentTarget) !== primaryEnvId || requested !== transition) return false;
              yield* request(WS_METHODS.serverReportClientActivity, {
                environmentId: primaryEnvId,
                clientId,
                clientKind: "mobile",
                visible: foreground,
                focused: foreground,
                recentlyInteracted: foreground,
                appState: normalizeAppState(appState),
                scopes: [...BASELINE_SCOPES, ...retainedMobileBackgroundScopes(primaryEnvId)],
                ttlMs: LEASE_TTL_MS,
                observedAt: DateTime.makeUnsafe(observedAtMs),
              });
              // A late success belongs only to the primary that actually sent it.
              target.lastReportedForeground = foreground;
              return false;
            }),
          );
        yield* Effect.gen(function* () {
          // Each retry needs a new entry reference, so this cannot spin; one deadline covers all.
          let replaced = true;
          while (replaced) {
            if ((yield* currentTarget) !== primaryEnvId || requested !== transition) return;
            replaced = yield* sendOnCurrentSupervisor(yield* currentEntry(primaryEnvId));
          }
        })
          // Not `ignore`: tearing down an environment mid-request interrupts its report,
          // and an interrupt leaking out here would end the transition listener for good.
          .pipe(Effect.timeout(`${REPORT_TIMEOUT_MS} millis`), Effect.ignoreCause);
      }).pipe(Effect.withSpan("mobile.backgroundActivity.reportPresence"));

    yield* Effect.acquireRelease(
      Effect.sync(() => {
        const subscription = AppState.addEventListener("change", (nextState) => {
          const changed = isForeground(appState) !== isForeground(nextState);
          appState = nextState;
          if (nextState === "active") {
            // Re-check widget presence on foreground return in case widgets were added/removed.
            sharedWidgetPresenceGate.invalidate();
          }
          if (changed) requestTransitionReport();
        });
        const removeQuiesce = subscribeNativeBackgroundQuiesce(() => {
          mobileSocketGovernor.onBackgroundQuiesce();
        });
        const removeLowPower = subscribeLowPowerMode(() => {
          // Keeps the native Low Power Mode observer live for ergonomics consumers.
        });
        return { subscription, removeQuiesce, removeLowPower };
      }),
      ({ subscription, removeQuiesce, removeLowPower }) =>
        Effect.sync(() => {
          subscription.remove();
          removeQuiesce();
          removeLowPower();
        }),
    );

    // Both refs replay their current value. Only a new primary or a reconnect needs fresh presence.
    const refreshTarget = () =>
      Effect.gen(function* () {
        const next = yield* currentTarget;
        if ((primary?.environmentId ?? null) === next) return;
        primary = next === null ? null : { environmentId: next, lastReportedForeground: null };
        requestTransitionReport();
      });
    yield* SubscriptionRef.changes(registry.entries).pipe(
      Stream.runForEach(refreshTarget),
      Effect.forkScoped,
    );
    yield* SubscriptionRef.changes(registry.networkStatus).pipe(
      Stream.runForEach(refreshTarget),
      Effect.forkScoped,
    );

    yield* Stream.fromQueue(transitionQueue).pipe(
      Stream.debounce("250 millis"),
      // Let the latest transition finish debouncing even while the first read is pending.
      Stream.buffer({ capacity: 1, strategy: "sliding" }),
      Stream.runForEach(reportPresence),
      Effect.forkScoped,
    );
  }),
);
