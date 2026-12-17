import { EnvironmentId } from "@goat2/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import * as ClientCapabilities from "../platform/capabilities.ts";
import {
  type ConnectionCatalogEntry,
  type ConnectionCredential,
  type ConnectionProfile,
  type ConnectionRegistration,
  type ConnectionRoute,
  type PlatformConnectionRegistration,
  type PrimaryConnectionRegistration,
  SshConnectionProfile,
  connectionRegistrationCatalogEntry,
} from "./catalog.ts";
import * as ConnectionCredentialStore from "./credentialStore.ts";
import * as ConnectionProfileStore from "./profileStore.ts";
import * as Connectivity from "./connectivity.ts";
import { makeEnvironmentEstablishmentSlots } from "./establishmentGate.ts";
import type {
  ConnectionAttemptError,
  ConnectionTarget,
  Goat2PenConnectionTarget,
  NetworkStatus,
  PersistedConnectionTarget,
  SupervisorConnectionState,
} from "./model.ts";
import { ConnectionBlockedError } from "./model.ts";
import * as Persistence from "../platform/persistence.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import * as ConnectionDriver from "./driver.ts";
import * as ConnectionWakeups from "./wakeups.ts";
import { makeKnownAddressCheck, unsupportedState } from "./registryPairing.ts";
import { checkSupervisorNow, type EnvironmentCheckOutcome } from "./checkNow.ts";
import { makeLeaseLock } from "./registryLeaseLock.ts";
import { tryPreserveConnectedScope } from "./registryRoutePreservation.ts";
import { withRoutes } from "./registryRoutes.ts";
import {
  EMPTY_ACTIVE_CONNECTION_DEMAND,
  activeDemandIds,
  mergeActiveConnectionDemand,
  type ActiveConnectionDemand,
  type NormalizedActiveConnectionDemand,
} from "./registryDemand.ts";

export { activeDemandIds, type ActiveConnectionDemand };
import {
  PullRequestRoutingPermissions,
  forgetRoutingTrust,
  pullRequestRoutingConnectionKey,
} from "./pullRequestRoutingPermissions.ts";
import {
  RELAY_ROUTE_ID,
  connectionRouteId,
  connectionRoutes,
  credentialConnectionId,
  entryWithRoutes,
  findRouteToSameAddress,
  hasSavedBearerRoute,
  mergeLearnedRoutes,
  routesAfterRemoving,
  upsertRoute,
  type ReportedEndpoint,
} from "./routes.ts";

const isSshConnectionProfile = Schema.is(SshConnectionProfile);

export class EnvironmentNotRegisteredError extends Schema.TaggedError<EnvironmentNotRegisteredError>()(
  "EnvironmentNotRegisteredError",
  {
    environmentId: EnvironmentId,
  },
) {
  override get message(): string {
    return `Environment ${this.environmentId} is not registered.`;
  }
}

export class PlatformEnvironmentRemovalError extends Schema.TaggedError<PlatformEnvironmentRemovalError>()(
  "PlatformEnvironmentRemovalError",
  {
    environmentId: EnvironmentId,
  },
) {
  override get message(): string {
    return `Platform-managed environment ${this.environmentId} cannot be removed.`;
  }
}

export class EnvironmentRegistry extends Context.Service<
  EnvironmentRegistry,
  {
    readonly entries: SubscriptionRef.SubscriptionRef<
      ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>
    >;
    readonly networkStatus: SubscriptionRef.SubscriptionRef<NetworkStatus>;
    readonly start: Effect.Effect<void>;
    /** Platform-managed entries are unchanged; known addresses are checked under the lease. */
    readonly register: (
      registration: ConnectionRegistration,
      options?: { readonly knownAddressOnly?: boolean; readonly unlessSameAddress?: boolean },
    ) => Effect.Effect<boolean, Persistence.ConnectionPersistenceError | ConnectionBlockedError>;
    readonly registerPen?: (target: Goat2PenConnectionTarget) => Effect.Effect<boolean, Persistence.ConnectionPersistenceError>;
    readonly registerPlatform: (registration: PrimaryConnectionRegistration) => Effect.Effect<void>;
    readonly assertKnownAddress: (
      route: ConnectionRoute,
    ) => Effect.Effect<void, ConnectionBlockedError>;
    readonly reconcilePlatform: (
      registrations: ReadonlyArray<PlatformConnectionRegistration>,
    ) => Effect.Effect<void>;
    readonly remove: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<
      void,
      | Persistence.ConnectionPersistenceError
      | ConnectionAttemptError
      | EnvironmentNotRegisteredError
      | PlatformEnvironmentRemovalError
    >;
    /**
     * Removing an environment's last route removes the environment, the same as
     * `remove`.
     */
    readonly removeRoute: (
      environmentId: EnvironmentId,
      routeId: string,
    ) => Effect.Effect<
      void,
      | Persistence.ConnectionPersistenceError
      | ConnectionAttemptError
      | EnvironmentNotRegisteredError
      | PlatformEnvironmentRemovalError
    >;
    readonly reorderRoutes: (
      environmentId: EnvironmentId,
      routeIds: ReadonlyArray<string>,
    ) => Effect.Effect<
      void,
      | Persistence.ConnectionPersistenceError
      | EnvironmentNotRegisteredError
      | PlatformEnvironmentRemovalError
      | ConnectionBlockedError
    >;
    readonly removeRelayEnvironments: () => Effect.Effect<
      void,
      | Persistence.ConnectionPersistenceError
      | ConnectionAttemptError
      | PlatformEnvironmentRemovalError
    >;
    readonly retryNow: (environmentId: EnvironmentId) => Effect.Effect<void>;
    /**
     * One bounded connection check (pull to refresh): skipped outside active demand, failed
     * without a running supervisor. Optional for test fakes; callers treat a missing one as skipped.
     */
    readonly checkNow?: (environmentId: EnvironmentId) => Effect.Effect<EnvironmentCheckOutcome>;
    /** Starts a new session for an enabled environment, so it reads the saved credential again. */
    readonly reconnect: (environmentId: EnvironmentId) => Effect.Effect<void>;
    readonly setEnabled: (
      environmentId: EnvironmentId,
      enabled: boolean,
    ) => Effect.Effect<
      void,
      | EnvironmentNotRegisteredError
      | Persistence.ConnectionPersistenceError
      | ConnectionBlockedError
    >;
    readonly setCompatibility: (
      environmentId: EnvironmentId,
      error: ConnectionBlockedError | null,
    ) => Effect.Effect<void, Persistence.ConnectionPersistenceError>;
    readonly setActiveDemand?: (demand: ActiveConnectionDemand) => Effect.Effect<void>;
    readonly activeDemandIds?: Effect.Effect<ReadonlySet<EnvironmentId> | null>;
    readonly state: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<SupervisorConnectionState, EnvironmentNotRegisteredError>;
    readonly stateChanges: (
      environmentId: EnvironmentId,
    ) => Stream.Stream<SupervisorConnectionState, EnvironmentNotRegisteredError>;
    readonly run: <A, E, R>(
      environmentId: EnvironmentId,
      effect: Effect.Effect<A, E, R>,
    ) => Effect.Effect<
      A,
      E | EnvironmentNotRegisteredError,
      Exclude<R, EnvironmentSupervisor.EnvironmentSupervisor>
    >;
    readonly runStream: <A, E, R>(
      environmentId: EnvironmentId,
      stream: Stream.Stream<A, E, R>,
    ) => Stream.Stream<
      A,
      E | EnvironmentNotRegisteredError,
      Exclude<R, EnvironmentSupervisor.EnvironmentSupervisor>
    >;
    readonly followStream: <A, E, R>(
      environmentId: EnvironmentId,
      stream: Stream.Stream<A, E, R>,
    ) => Stream.Stream<A, E, Exclude<R, EnvironmentSupervisor.EnvironmentSupervisor>>;
  }
>()("@goat/client-runtime/connection/registry/EnvironmentRegistry") {}

interface EnvironmentServiceScope {
  readonly entry: ConnectionCatalogEntry;
  readonly supervisor: EnvironmentSupervisor.EnvironmentSupervisor["Service"];
  readonly scope: Scope.Closeable;
}

export interface EnvironmentRegistryOptions {
  readonly maxConcurrentConnections?: number;
  readonly useFullJitterReconnectBackoff?: boolean;
}

/** @public */
export const makeWithOptions = (options: EnvironmentRegistryOptions = {}) =>
  Effect.gen(function* () {
  const registryScope = yield* Scope.Scope;
  const storage = yield* Persistence.ConnectionTargetStore;
  const registrations = yield* Persistence.ConnectionRegistrationStore;
  const cache = yield* Persistence.EnvironmentCacheStore;
  const ownedDataCleanup = yield* Persistence.EnvironmentOwnedDataCleanup;
  const profiles = yield* ConnectionProfileStore.ConnectionProfileStore;
  const credentials = yield* ConnectionCredentialStore.ConnectionCredentialStore;
  const pullRequestRoutingPermissions = yield* PullRequestRoutingPermissions;
  const connectivity = yield* Connectivity.Connectivity;
  const driver = yield* ConnectionDriver.ConnectionDriver;
  const wakeups = yield* ConnectionWakeups.ConnectionWakeups;
  const ssh = yield* ClientCapabilities.SshEnvironmentGateway;
  const persistedTargets = yield* storage.list;
  const disabledEnvironmentIds = new Set(yield* storage.listDisabled);
  const loadRoute = Effect.fn("EnvironmentRegistry.loadRoute")(function* (
    target: ConnectionTarget,
  ) {
    const profile: Option.Option<ConnectionProfile> =
      target._tag === "BearerConnectionTarget" ||
      target._tag === "SshConnectionTarget" ||
      target._tag === "HubProxyConnectionTarget"
        ? yield* profiles.get(target.connectionId)
        : Option.none();
    return { target, profile } satisfies ConnectionRoute;
  });
  const persistedRoutesByEnvironment = new Map<EnvironmentId, Array<ConnectionTarget>>();
  for (const target of persistedTargets) {
    const routes = persistedRoutesByEnvironment.get(target.environmentId) ?? [];
    routes.push(target);
    persistedRoutesByEnvironment.set(target.environmentId, routes);
  }
  const initialEntries = new Map(
    yield* Effect.forEach(
      persistedRoutesByEnvironment,
      Effect.fn("EnvironmentRegistry.loadCatalogEntry")(function* ([environmentId, targets]) {
        const loaded = yield* Effect.forEach(targets, loadRoute, { concurrency: "unbounded" });
        const seen = new Set<string>();
        const usable = loaded.filter((route) => {
          const id = connectionRouteId(route.target);
          if (seen.has(id)) return false;
          seen.add(id);
          return !(id.startsWith("learned:") && Option.isNone(route.profile));
        });
        const routes = usable.length > 0 ? usable : loaded.slice(0, 1);
        const first = routes[0]!;
        return [
          environmentId,
          entryWithRoutes(
            {
              target: first.target,
              profile: first.profile,
              enabled: !disabledEnvironmentIds.has(environmentId),
            },
            routes,
          ),
        ] as const;
      }),
      { concurrency: "unbounded" },
    ),
  );
  const entries =
    yield* SubscriptionRef.make<ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>>(initialEntries);
  const networkStatus = yield* SubscriptionRef.make(yield* connectivity.status);
  const serviceScopes = yield* SubscriptionRef.make<
    ReadonlyMap<EnvironmentId, EnvironmentServiceScope>
  >(new Map());
  const platformEnvironmentIds = yield* Ref.make<ReadonlySet<EnvironmentId>>(new Set());
  const persistedEnvironmentIds = yield* Ref.make<ReadonlySet<EnvironmentId>>(
    new Set(persistedRoutesByEnvironment.keys()),
  );
  const started = yield* Ref.make(false);
  const activeDemand = yield* Ref.make<NormalizedActiveConnectionDemand>(
    EMPTY_ACTIVE_CONNECTION_DEMAND,
  );
  const demandLock = yield* Semaphore.make(1);
  const withLeaseLock = yield* makeLeaseLock;
  const establishmentSlot = makeEnvironmentEstablishmentSlots();

  const currentActiveDemandIds = Effect.gen(function* () {
    return activeDemandIds(
      yield* SubscriptionRef.get(entries),
      yield* Ref.get(activeDemand),
      options.maxConcurrentConnections,
    );
  });

  const isInActiveDemand = (environmentId: EnvironmentId) =>
    currentActiveDemandIds.pipe(Effect.map((ids) => ids === null || ids.has(environmentId)));
  const boundedDemand = options.maxConcurrentConnections !== undefined;

  const getEntry = Effect.fn("EnvironmentRegistry.getEntry")(function* (
    environmentId: EnvironmentId,
  ) {
    const entry = (yield* SubscriptionRef.get(entries)).get(environmentId);
    if (entry === undefined) {
      return yield* new EnvironmentNotRegisteredError({
        environmentId,
      });
    }
    return entry;
  });

  const closeServiceScope = Effect.fn("EnvironmentRegistry.closeServiceScope")(function* (
    environmentId: EnvironmentId,
  ) {
    const current = yield* SubscriptionRef.get(serviceScopes);
    const lease = current.get(environmentId);
    if (lease === undefined) {
      return;
    }
    const next = new Map(current);
    next.delete(environmentId);
    yield* SubscriptionRef.set(serviceScopes, next);
    yield* Scope.close(lease.scope, Exit.void);
  });

  const createServiceScope = Effect.fn("EnvironmentRegistry.createServiceScope")(
    (entry: ConnectionCatalogEntry) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const environmentId = entry.target.environmentId;
          const demanded = yield* isInActiveDemand(environmentId);
          const scope = yield* Scope.fork(registryScope);
          const supervisor = yield* EnvironmentSupervisor.make(entry, {
            // Seed the intent to avoid publishing a false switched-off state
            // before an enabled, compatible environment starts connecting.
            initiallyDesired: entry.enabled && entry.unsupportedReason === undefined && demanded,
            establishmentSlot: establishmentSlot(entry),
            ...(options.useFullJitterReconnectBackoff !== undefined
              ? { useFullJitterReconnectBackoff: options.useFullJitterReconnectBackoff }
              : {}),
            learnRoutes: (input) => learnRoutes({ environmentId, ...input }),
          }).pipe(
            Effect.provideService(Connectivity.Connectivity, connectivity),
            Effect.provideService(ConnectionDriver.ConnectionDriver, driver),
            Effect.provideService(ConnectionWakeups.ConnectionWakeups, wakeups),
            Scope.provide(scope),
            Effect.onError(() => Scope.close(scope, Exit.void)),
          );
          yield* SubscriptionRef.update(serviceScopes, (current) => {
            const next = new Map(current);
            next.set(environmentId, { entry, supervisor, scope });
            return next;
          });
          yield* SubscriptionRef.changes(supervisor.state).pipe(
            Stream.runForEach((state) =>
              state.phase === "blocked" && state.lastFailure?.reason === "unsupported"
                ? setCompatibility(environmentId, state.lastFailure)
                : Effect.void,
            ),
            Effect.forkIn(scope),
          );
          return supervisor;
        }),
      ),
  );

  const acquireSupervisor = Effect.fn("EnvironmentRegistry.acquireSupervisor")(function* (
    environmentId: EnvironmentId,
  ) {
    return yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const entry = yield* getEntry(environmentId);
        const existing = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
        if (existing !== undefined) {
          if (Equal.equals(existing.entry, entry)) {
            return existing.supervisor;
          }
          yield* closeServiceScope(environmentId);
        }
        return yield* createServiceScope(entry);
      }),
    );
  });

  const run: EnvironmentRegistry["Service"]["run"] = Effect.fn("EnvironmentRegistry.run")(
    function* <A, E, R>(environmentId: EnvironmentId, effect: Effect.Effect<A, E, R>) {
      const supervisor = yield* acquireSupervisor(environmentId);
      return yield* Effect.provideService(
        effect,
        EnvironmentSupervisor.EnvironmentSupervisor,
        supervisor,
      );
    },
  );

  const runStream: EnvironmentRegistry["Service"]["runStream"] = <A, E, R>(
    environmentId: EnvironmentId,
    stream: Stream.Stream<A, E, R>,
  ) =>
    Stream.unwrap(
      acquireSupervisor(environmentId).pipe(
        Effect.map((supervisor) =>
          Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
        ),
      ),
    );

  const followStream: EnvironmentRegistry["Service"]["followStream"] = <A, E, R>(
    environmentId: EnvironmentId,
    stream: Stream.Stream<A, E, R>,
  ) =>
    Stream.concat(
      Stream.fromEffect(SubscriptionRef.get(entries)),
      SubscriptionRef.changes(entries),
    ).pipe(
      Stream.map((current) => Option.fromUndefinedOr(current.get(environmentId))),
      Stream.changesWith(
        (previous, current) => Option.getOrNull(previous) === Option.getOrNull(current),
      ),
      Stream.switchMap(
        Option.match({
          onNone: () => Stream.empty,
          onSome: () =>
            Stream.unwrap(
              acquireSupervisor(environmentId).pipe(
                Effect.match({
                  onFailure: () => Stream.empty,
                  onSuccess: (supervisor) =>
                    Stream.provideService(
                      stream,
                      EnvironmentSupervisor.EnvironmentSupervisor,
                      supervisor,
                    ),
                }),
              ),
            ),
        }),
      ),
    );

  const start = Effect.gen(function* () {
    if (yield* Ref.getAndSet(started, true)) {
      return;
    }
    const demanded = yield* currentActiveDemandIds;
    const startIds =
      demanded === null
        ? [...persistedRoutesByEnvironment.keys()]
        : [...persistedRoutesByEnvironment.keys()].filter((id) => demanded.has(id));
    yield* Effect.forEach(
      startIds,
      (environmentId) =>
        acquireSupervisor(environmentId).pipe(
          Effect.catchTags({ EnvironmentNotRegisteredError: () => Effect.void }),
        ),
      {
        concurrency: "unbounded",
        discard: true,
      },
    );
  }).pipe(Effect.withSpan("EnvironmentRegistry.start"));

  const installEntryLocked = Effect.fn("EnvironmentRegistry.installEntryLocked")(function* (
    entry: ConnectionCatalogEntry,
    options?: {
      readonly retainEquivalentRuntime?: boolean;
      readonly preserveConnectedRouteIdNotEqual?: string;
    },
  ) {
    const target = entry.target;
    const previous = (yield* SubscriptionRef.get(entries)).get(target.environmentId);
    const existingScope = (yield* SubscriptionRef.get(serviceScopes)).get(target.environmentId);
    if (
      options?.retainEquivalentRuntime === true &&
      previous !== undefined &&
      Equal.equals(previous, entry) &&
      existingScope !== undefined &&
      Equal.equals(existingScope.entry, entry)
    ) {
      return;
    }

    const preserved = yield* tryPreserveConnectedScope({
      previous,
      entry,
      existingScope,
      registeredRouteId: options?.preserveConnectedRouteIdNotEqual,
      serviceScopes,
      entries,
    });
    if (preserved) return;

    yield* closeServiceScope(target.environmentId);
    yield* SubscriptionRef.update(entries, (current) => {
      const next = new Map(current);
      next.set(target.environmentId, entry);
      return next;
    });
    // Under bounded demand a machine outside the demand set is not dialed, so it needs no supervisor yet: the first
    // reader (acquireSupervisor) or the demand that reaches it (setActiveDemand) creates one, as `start` leaves it.
    // Read after the entry is stored, because the demand set is computed from the entries.
    if (boundedDemand && !(yield* isInActiveDemand(target.environmentId))) return;
    yield* createServiceScope(entry);
  });

  const persistedRoutes = (entry: ConnectionCatalogEntry) =>
    connectionRoutes(entry).map((route) => route.target as PersistedConnectionTarget);

  const assertKnownAddress = makeKnownAddressCheck(platformEnvironmentIds, entries);

  const register = Effect.fn("EnvironmentRegistry.register")(function* (
    registration: ConnectionRegistration,
    options?: { readonly knownAddressOnly?: boolean; readonly unlessSameAddress?: boolean },
  ) {
    const registered = connectionRegistrationCatalogEntry(registration);
    const environmentId = registered.target.environmentId;
    const route: ConnectionRoute = { target: registered.target, profile: registered.profile };
    return yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        if ((yield* Ref.get(platformEnvironmentIds)).has(environmentId)) {
          return false;
        }
        if (options?.knownAddressOnly === true) {
          yield* assertKnownAddress(route);
        }
        const previous = (yield* SubscriptionRef.get(entries)).get(environmentId);
        let entry = registered;
        if (previous !== undefined) {
          const existing = connectionRoutes(previous);
          if (
            options?.unlessSameAddress &&
            findRouteToSameAddress(
              existing.filter(
                (item) => connectionRouteId(item.target) !== connectionRouteId(route.target),
              ),
              route,
            )
          )
            return false;
          const sameAddress = findRouteToSameAddress(existing, route);
          const routes = existing.filter(
            (existing) =>
              existing !== sameAddress ||
              connectionRouteId(existing.target) === connectionRouteId(route.target),
          );
          const next = withRoutes(previous, upsertRoute(routes, route));
          if (next.addressesChanged) {
            yield* forgetRoutingTrust(
              pullRequestRoutingPermissions,
              environmentId,
              "register-connection",
            );
          }
          entry = next.entry;
        }
        yield* registrations.register(registration, persistedRoutes(entry));
        yield* Ref.update(persistedEnvironmentIds, (current) =>
          new Set(current).add(environmentId),
        );
        yield* installEntryLocked(entry, {
          preserveConnectedRouteIdNotEqual: connectionRouteId(route.target),
        });
        return true;
      }),
    );
  });

  const replaceRoutesLocked = Effect.fn("EnvironmentRegistry.replaceRoutesLocked")(function* (
    previous: ConnectionCatalogEntry,
    routes: ReadonlyArray<ConnectionRoute>,
  ) {
    const environmentId = previous.target.environmentId;
    const next = withRoutes(previous, routes);
    if (next.addressesChanged) {
      yield* forgetRoutingTrust(
        pullRequestRoutingPermissions,
        environmentId,
        "set-connection-routes",
      );
    }
    yield* registrations.setRoutes(environmentId, persistedRoutes(next.entry));
    yield* installEntryLocked(next.entry);
  });

  const registerPen = Effect.fn("EnvironmentRegistry.registerPen")(function* (target: Goat2PenConnectionTarget) {
    return yield* withLeaseLock(target.environmentId, Effect.gen(function* () {
      if ((yield* Ref.get(platformEnvironmentIds)).has(target.environmentId)) return false;
      const previous = (yield* SubscriptionRef.get(entries)).get(target.environmentId);
      const route: ConnectionRoute = { target, profile: Option.none() };
      let entry: ConnectionCatalogEntry = { target, profile: Option.none(), enabled: true };
      if (previous !== undefined) {
        const next = withRoutes(previous, upsertRoute(connectionRoutes(previous), route));
        if (next.addressesChanged) {
          yield* forgetRoutingTrust(pullRequestRoutingPermissions, target.environmentId, "register-connection");
        }
        entry = next.entry;
      }
      yield* registrations.setRoutes(target.environmentId, persistedRoutes(entry));
      yield* Ref.update(persistedEnvironmentIds, (current) => new Set(current).add(target.environmentId));
      yield* installEntryLocked(entry);
      return true;
    }));
  });

  const userEntry = Effect.fn("EnvironmentRegistry.userEntry")(function* (
    environmentId: EnvironmentId,
  ) {
    if ((yield* Ref.get(platformEnvironmentIds)).has(environmentId)) {
      return yield* new PlatformEnvironmentRemovalError({ environmentId });
    }
    return yield* getEntry(environmentId);
  });

  const installPlatformRegistration = Effect.fn("EnvironmentRegistry.installPlatformRegistration")(
    function* (registration: PlatformConnectionRegistration) {
      const registered = connectionRegistrationCatalogEntry(registration);
      const target = registered.target;
      return yield* withLeaseLock(
        target.environmentId,
        Effect.gen(function* () {
          let applied = true;
          const previous = (yield* SubscriptionRef.get(entries)).get(target.environmentId);
          const entry: ConnectionCatalogEntry =
            previous?.unsupportedReason !== undefined &&
            pullRequestRoutingConnectionKey(previous) ===
              pullRequestRoutingConnectionKey(registered)
              ? { ...registered, ...unsupportedState(previous) }
              : registered;
          const persisted = (yield* Ref.get(persistedEnvironmentIds)).has(target.environmentId);
          if (
            persisted ||
            (previous !== undefined &&
              pullRequestRoutingConnectionKey(previous) !== pullRequestRoutingConnectionKey(entry))
          ) {
            const revoked = yield* pullRequestRoutingPermissions.forget(target.environmentId).pipe(
              Effect.tapError((error) =>
                Effect.logWarning(
                  "Could not clear pull request routing permission for a platform environment.",
                  {
                    environmentId: target.environmentId,
                    error,
                  },
                ),
              ),
              Effect.exit,
            );
            if (Exit.isFailure(revoked)) return false;
          }
          yield* Ref.update(platformEnvironmentIds, (current) => {
            const next = new Set(current);
            next.add(target.environmentId);
            return next;
          });

          // Secondary desktop-local backends (e.g. a parallel WSL backend) live
          // on their own loopback origin, so they authenticate with a bearer
          // token instead of the primary's same-origin cookie. Stash it where
          // the resolver's bearer broker looks it up.
          let bearerChanged = false;
          if (registration._tag === "BearerConnectionRegistration") {
            const stored = yield* credentials
              .get(registration.target.connectionId)
              .pipe(Effect.orElseSucceed(() => Option.none<ConnectionCredential>()));
            bearerChanged =
              Option.isSome(stored) && !Equal.equals(stored.value, registration.credential);
          }

          if (persisted) {
            const removed = yield* registrations.remove(target.environmentId).pipe(
              Effect.tap(() =>
                Ref.update(persistedEnvironmentIds, (current) => {
                  const next = new Set(current);
                  next.delete(target.environmentId);
                  return next;
                }),
              ),
              Effect.as(true),
              Effect.catch((error) =>
                Effect.logWarning(
                  "Could not remove a persisted registration shadowed by a platform environment.",
                  {
                    environmentId: target.environmentId,
                    error,
                  },
                ).pipe(Effect.as(false)),
              ),
            );
            applied &&= removed;
          }

          let bearerReplaced = false;
          if (registration._tag === "BearerConnectionRegistration") {
            const written = yield* credentials
              .put(registration.target.connectionId, registration.credential)
              .pipe(
                Effect.as(true),
                Effect.catch((error) =>
                  Effect.logWarning("Could not store the platform bearer credential.", {
                    environmentId: target.environmentId,
                    error,
                  }).pipe(Effect.as(false)),
                ),
              );
            // Only a bearer that was actually stored can be retried with; a
            // failed write leaves the rejected one in place.
            bearerReplaced = written && bearerChanged;
            applied &&= written;
          }

          yield* installEntryLocked(entry, { retainEquivalentRuntime: true });

          if (bearerReplaced && registration._tag === "BearerConnectionRegistration") {
            const scope = (yield* SubscriptionRef.get(serviceScopes)).get(target.environmentId);
            if (scope !== undefined) {
              const state = yield* SubscriptionRef.get(scope.supervisor.state);
              if (
                state.phase === "connecting" ||
                state.phase === "backoff" ||
                (state.phase === "blocked" &&
                  state.lastFailure?._tag === "ConnectionBlockedError" &&
                  state.lastFailure.reason === "authentication")
              ) {
                yield* scope.supervisor.retryNow;
              } else if (state.phase === "connected") {
                const token = registration.credential.token;
                yield* SubscriptionRef.updateSome(scope.supervisor.prepared, (current) =>
                  Option.isSome(current) &&
                  current.value.target._tag === "BearerConnectionTarget" &&
                  credentialConnectionId(current.value.target.connectionId) ===
                    registration.target.connectionId &&
                  current.value.httpAuthorization?._tag === "Bearer" &&
                  current.value.httpAuthorization.token !== token
                    ? Option.some(
                        Option.some({
                          ...current.value,
                          httpAuthorization: { _tag: "Bearer", token },
                        }),
                      )
                    : Option.none(),
                );
              }
            }
          }
          return applied;
        }),
      );
    },
  );

  const removePlatformEnvironment = Effect.fn("EnvironmentRegistry.removePlatformEnvironment")(
    function* (environmentId: EnvironmentId) {
      return yield* withLeaseLock(
        environmentId,
        Effect.gen(function* () {
          const entry = (yield* SubscriptionRef.get(entries)).get(environmentId);
          const revoked = yield* pullRequestRoutingPermissions.forget(environmentId).pipe(
            Effect.tapError((error) =>
              Effect.logWarning(
                "Could not clear pull request routing permission after platform removal.",
                {
                  environmentId,
                  error,
                },
              ),
            ),
            Effect.exit,
          );
          if (Exit.isFailure(revoked)) return false;
          yield* Ref.update(platformEnvironmentIds, (current) => {
            const next = new Set(current);
            next.delete(environmentId);
            return next;
          });
          yield* closeServiceScope(environmentId);
          yield* SubscriptionRef.update(entries, (current) => {
            const next = new Map(current);
            next.delete(environmentId);
            return next;
          });
          if (entry !== undefined && entry.target._tag === "BearerConnectionTarget") {
            yield* credentials.remove(entry.target.connectionId).pipe(
              Effect.catch((error) =>
                Effect.logWarning("Could not clear the platform bearer credential.", {
                  environmentId,
                  error,
                }),
              ),
            );
          }
          yield* Effect.all(
            [
              cache.clear(environmentId).pipe(
                Effect.catch((error) =>
                  Effect.logWarning("Could not clear cached environment data after removal.", {
                    environmentId,
                    error,
                  }),
                ),
              ),
              ownedDataCleanup.clear(environmentId),
            ],
            { concurrency: "unbounded", discard: true },
          );
          return true;
        }),
      );
    },
  );

  /** Succeeds with `false` when a best-effort write failed, so an identical repeat retries it. */
  const applyPlatformRegistrations = Effect.fn("EnvironmentRegistry.reconcilePlatform")(function* (
    platformRegistrations: ReadonlyArray<PlatformConnectionRegistration>,
  ) {
    const desiredIds = new Set(
      platformRegistrations.map((registration) => registration.target.environmentId),
    );
    const currentPlatformIds = yield* Ref.get(platformEnvironmentIds);
    const removed = yield* Effect.forEach(currentPlatformIds, (environmentId) =>
      desiredIds.has(environmentId)
        ? Effect.succeed(true)
        : removePlatformEnvironment(environmentId),
    );
    const installed = yield* Effect.forEach(platformRegistrations, installPlatformRegistration);
    return [...removed, ...installed].every(Boolean);
  });

  const reconcileLock = yield* Semaphore.make(1);
  let appliedPlatformRegistrations: ReadonlyArray<PlatformConnectionRegistration> | undefined;
  const registerPlatform = Effect.fn("EnvironmentRegistry.registerPlatform")(function* (
    registration: PrimaryConnectionRegistration,
  ) {
    appliedPlatformRegistrations = undefined;
    yield* installPlatformRegistration(registration);
  }, reconcileLock.withPermits(1));
  // Untraced: platforms repeat unchanged registrations every few seconds, and a
  // span per poll would make idle clients export traces continuously.
  const reconcilePlatform = Effect.fnUntraced(function* (
    platformRegistrations: ReadonlyArray<PlatformConnectionRegistration>,
  ) {
    if (Equal.equals(appliedPlatformRegistrations, platformRegistrations)) return;
    appliedPlatformRegistrations = undefined;
    if (yield* applyPlatformRegistrations(platformRegistrations)) {
      appliedPlatformRegistrations = platformRegistrations;
    }
  }, reconcileLock.withPermits(1));

  /** Callers hold its lease lock. */
  const removeLocked = Effect.fn("EnvironmentRegistry.removeLocked")(function* (
    environmentId: EnvironmentId,
  ) {
    if ((yield* Ref.get(platformEnvironmentIds)).has(environmentId)) {
      return yield* new PlatformEnvironmentRemovalError({
        environmentId,
      });
    }
    const entry = yield* getEntry(environmentId);

    yield* pullRequestRoutingPermissions.forget(environmentId);
    yield* registrations.remove(environmentId);
    yield* Ref.update(persistedEnvironmentIds, (current) => {
      const next = new Set(current);
      next.delete(environmentId);
      return next;
    });
    yield* closeServiceScope(environmentId);
    yield* SubscriptionRef.update(entries, (current) => {
      const next = new Map(current);
      next.delete(environmentId);
      return next;
    });
    yield* Effect.all(
      [
        cache.clear(environmentId).pipe(
          Effect.catch((error) =>
            Effect.logWarning("Could not clear cached environment data after removal.", {
              environmentId,
              error,
            }),
          ),
        ),
        ownedDataCleanup.clear(environmentId),
      ],
      { concurrency: "unbounded", discard: true },
    );

    yield* forkSshTeardown(entry);
  });

  const remove = Effect.fn("EnvironmentRegistry.remove")(function* (environmentId: EnvironmentId) {
    return yield* withLeaseLock(environmentId, removeLocked(environmentId));
  });

  const disconnectSsh = (environmentId: EnvironmentId, profile: SshConnectionProfile) =>
    ssh.disconnect(profile.target).pipe(
      Effect.tapError((error) =>
        Effect.logWarning("Could not disconnect the managed SSH environment.", {
          environmentId,
          error,
        }),
      ),
      Effect.ignore,
    );

  /**
   * Stops the managed SSH backends behind an entry without waiting for them.
   * The desktop disconnect queues behind an in-flight launch and then stops the
   * remote server over SSH, so it can take as long as the host takes to answer.
   * Awaiting it would hold this environment's lease lock and the shared catalog
   * command queue, freezing every environment switch until the window reloads.
   * `startImmediately` sends the request before the caller returns, so a quick
   * off-then-on still reaches the desktop in order; the desktop drops a
   * disconnect that a newer reconnect overtook.
   *
   * One teardown per route runs at a time. Another off while it is stalled
   * only marks it to run again, and the rerun happens only if the route is
   * still off when the first one returns. A stuck host therefore holds one
   * fiber and one desktop request however often the switch flips.
   */
  const sshTeardowns = new Map<string, { again: boolean }>();
  const sshRouteWanted = (environmentId: EnvironmentId, routeId: string) =>
    SubscriptionRef.get(entries).pipe(
      Effect.map((current) => {
        const entry = current.get(environmentId);
        return (
          entry !== undefined &&
          entry.enabled &&
          connectionRoutes(entry).some((route) => connectionRouteId(route.target) === routeId)
        );
      }),
    );
  const forkSshDisconnect = (environmentId: EnvironmentId, route: ConnectionRoute) => {
    const profile = Option.getOrNull(route.profile);
    if (profile === null || !isSshConnectionProfile(profile)) return Effect.void;
    const routeId = connectionRouteId(route.target);
    const key = `${environmentId}\u0000${routeId}`;
    return Effect.suspend(() => {
      const inFlight = sshTeardowns.get(key);
      if (inFlight !== undefined) {
        inFlight.again = true;
        return Effect.void;
      }
      const teardown = { again: false };
      sshTeardowns.set(key, teardown);
      const run: Effect.Effect<void> = disconnectSsh(environmentId, profile).pipe(
        Effect.andThen(
          Effect.suspend(() => {
            if (!teardown.again) return Effect.void;
            teardown.again = false;
            return sshRouteWanted(environmentId, routeId).pipe(
              Effect.flatMap((wanted) => (wanted ? Effect.void : run)),
            );
          }),
        ),
      );
      return run.pipe(
        Effect.ensuring(Effect.sync(() => sshTeardowns.delete(key))),
        Effect.forkIn(registryScope, { startImmediately: true }),
        Effect.asVoid,
      );
    });
  };
  const forkSshTeardown = (entry: ConnectionCatalogEntry) =>
    Effect.forEach(
      connectionRoutes(entry),
      (route) => forkSshDisconnect(entry.target.environmentId, route),
      { discard: true },
    );

  // Plain HTTP routes are unusable from an HTTPS page, which blocks mixed content.
  const { location }: typeof globalThis & { location?: Pick<URL, "protocol"> } = globalThis;
  const allowInsecureRoutes = typeof location === "undefined" || location.protocol !== "https:";

  /**
   * Learned routes reuse the active route's credential, so they do not revoke pull request routing
   * trust the way a newly paired address does.
   */
  const learnRoutes = Effect.fn("EnvironmentRegistry.learnRoutes")(function* (input: {
    readonly environmentId: EnvironmentId;
    readonly activeRoute: ConnectionRoute;
    readonly reported: ReadonlyArray<ReportedEndpoint>;
  }) {
    return yield* withLeaseLock(
      input.environmentId,
      Effect.gen(function* () {
        if ((yield* Ref.get(platformEnvironmentIds)).has(input.environmentId)) {
          return Option.none<ConnectionCatalogEntry>();
        }
        const entry = (yield* SubscriptionRef.get(entries)).get(input.environmentId);
        if (entry === undefined) return Option.none<ConnectionCatalogEntry>();
        const routes = mergeLearnedRoutes({
          entry,
          activeRoute: input.activeRoute,
          reported: input.reported,
          allowInsecure: allowInsecureRoutes,
        });
        if (routes === null) return Option.none<ConnectionCatalogEntry>();
        const next = entryWithRoutes(entry, routes);
        const previousProfiles = new Map(
          connectionRoutes(entry).map((route) => [
            connectionRouteId(route.target),
            Option.getOrNull(route.profile),
          ]),
        );
        for (const route of routes) {
          const profile = Option.getOrNull(route.profile);
          if (
            profile === null ||
            previousProfiles.get(connectionRouteId(route.target)) === profile
          ) {
            continue;
          }
          yield* profiles.put(profile);
        }
        yield* registrations.setRoutes(input.environmentId, persistedRoutes(next));
        const lease = (yield* SubscriptionRef.get(serviceScopes)).get(input.environmentId);
        if (lease !== undefined) {
          yield* SubscriptionRef.update(serviceScopes, (current) =>
            new Map(current).set(input.environmentId, { ...lease, entry: next }),
          );
        }
        yield* SubscriptionRef.update(entries, (current) =>
          new Map(current).set(input.environmentId, next),
        );
        return Option.some(next);
      }),
    ).pipe(
      Effect.catch((error) =>
        Effect.logWarning("Could not save routes learned from the environment.", {
          environmentId: input.environmentId,
          error,
        }).pipe(Effect.as(Option.none<ConnectionCatalogEntry>())),
      ),
    );
  });

  const removeRoute = Effect.fn("EnvironmentRegistry.removeRoute")(function* (
    environmentId: EnvironmentId,
    routeId: string,
  ) {
    // One lock for the whole decision: a route registered between "this was
    // the last route" and the removal must not be deleted with it.
    yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const entry = yield* userEntry(environmentId);
        const routes = connectionRoutes(entry);
        const route = routes.find((candidate) => connectionRouteId(candidate.target) === routeId);
        if (route === undefined) return;
        const remaining = routesAfterRemoving(routes, routeId);
        if (remaining.length === 0) return yield* removeLocked(environmentId);
        yield* replaceRoutesLocked(entry, remaining);
        yield* forkSshDisconnect(environmentId, route);
      }),
    );
  });

  const reorderRoutes = Effect.fn("EnvironmentRegistry.reorderRoutes")(function* (
    environmentId: EnvironmentId,
    routeIds: ReadonlyArray<string>,
  ) {
    yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const entry = yield* userEntry(environmentId);
        const routes = connectionRoutes(entry);
        const byId = new Map(routes.map((route) => [connectionRouteId(route.target), route]));
        const reordered = routeIds.flatMap((id) => byId.get(id) ?? []);
        if (reordered.length !== routes.length || new Set(routeIds).size !== routes.length) {
          return yield* new ConnectionBlockedError({
            reason: "configuration",
            detail: "The route order must list every saved route once.",
          });
        }
        if (reordered.every((route, index) => route === routes[index])) return;
        yield* replaceRoutesLocked(entry, reordered);
      }),
    );
  });

  const removeRelayEnvironments = Effect.fn("EnvironmentRegistry.removeRelayEnvironments")(
    function* () {
      const relayEnvironmentIds = [...(yield* SubscriptionRef.get(entries)).values()]
        .filter((entry) =>
          connectionRoutes(entry).some((route) => route.target._tag === "RelayConnectionTarget"),
        )
        .map((entry) => entry.target.environmentId);

      yield* Effect.forEach(
        relayEnvironmentIds,
        (environmentId) =>
          removeRoute(environmentId, RELAY_ROUTE_ID).pipe(
            Effect.catchTags({ EnvironmentNotRegisteredError: () => Effect.void }),
          ),
        {
          concurrency: "unbounded",
          discard: true,
        },
      );
    },
  );

  const retryNow = (environmentId: EnvironmentId) =>
    acquireSupervisor(environmentId).pipe(
      Effect.flatMap((supervisor) => supervisor.retryNow),
      Effect.catchTags({ EnvironmentNotRegisteredError: () => Effect.void }),
      Effect.withSpan("EnvironmentRegistry.retryNow"),
    );
  const checkNow = Effect.fn("EnvironmentRegistry.checkNow")(function* (
    environmentId: EnvironmentId,
  ) {
    // A sleeping machine under bounded demand is not dialed by a pull.
    if (options.maxConcurrentConnections !== undefined && !(yield* isInActiveDemand(environmentId))) {
      return "skipped" as const;
    }
    const lease = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
    if (lease === undefined) return "failed" as const;
    return yield* checkSupervisorNow(lease.supervisor);
  });
  const reconnect = Effect.fn("EnvironmentRegistry.reconnect")(function* (
    environmentId: EnvironmentId,
  ) {
    const entry = (yield* SubscriptionRef.get(entries)).get(environmentId);
    if (entry === undefined || !entry.enabled || entry.unsupportedReason !== undefined) {
      return;
    }
    // When bounded demand gating is active, an explicit reconnect promotes the environment
    // into focused demand so the user can always connect a machine outside the current window.
    if (options.maxConcurrentConnections !== undefined && !(yield* isInActiveDemand(environmentId))) {
      yield* setActiveDemand({ focusedEnvironmentId: environmentId });
      return;
    }
    // Under setEnabled's lock and uninterrupted, so the pair never leaves the intent half-changed.
    yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const lease = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
        if (
          lease === undefined ||
          !(yield* SubscriptionRef.get(entries)).get(environmentId)?.enabled
        )
          return;
        yield* lease.supervisor.disconnect;
        yield* lease.supervisor.connect;
      }),
    ).pipe(Effect.uninterruptible);
  });
  const setEnabled = Effect.fn("EnvironmentRegistry.setEnabled")(function* (
    environmentId: EnvironmentId,
    enabled: boolean,
  ) {
    yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const entry = yield* getEntry(environmentId);
        const retryUnsupported = enabled && entry.unsupportedReason !== undefined;
        if (retryUnsupported && !hasSavedBearerRoute(entry)) {
          return yield* new ConnectionBlockedError({
            reason: "unsupported",
            detail: entry.unsupportedReason,
          });
        }
        if (entry.enabled === enabled && !retryUnsupported) {
          return;
        }
        if (!(yield* Ref.get(platformEnvironmentIds)).has(environmentId)) {
          yield* registrations.setEnabled(environmentId, enabled);
        }
        // A cached rejection can outlive a server update.
        const { unsupportedReason: _reason, serverUpdateRequired: _update, ...rest } = entry;
        const next: ConnectionCatalogEntry = { ...(retryUnsupported ? rest : entry), enabled };
        // Update the lease in place so the supervisor keeps its generation and
        // durable streams; `installEntryLocked` would tear it down instead.
        const lease = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
        if (lease !== undefined) {
          yield* SubscriptionRef.update(serviceScopes, (current) => {
            const nextScopes = new Map(current);
            nextScopes.set(environmentId, { ...lease, entry: next });
            return nextScopes;
          });
        }
        yield* SubscriptionRef.update(entries, (current) => {
          const nextEntries = new Map(current);
          nextEntries.set(environmentId, next);
          return nextEntries;
        });
        const shouldConnect = enabled && (yield* isInActiveDemand(environmentId));
        if (lease !== undefined) {
          yield* shouldConnect ? lease.supervisor.connect : lease.supervisor.disconnect;
        } else if (shouldConnect) {
          yield* createServiceScope(next);
        }
        // The supervisor only owns the RPC session. A managed SSH backend and
        // its tunnel outlive it, so switching off tears those down as well.
        if (!enabled) {
          yield* forkSshTeardown(entry);
        }
      }),
    );
  });

  const state = Effect.fn("EnvironmentRegistry.state")(function* (environmentId: EnvironmentId) {
    const supervisor = yield* acquireSupervisor(environmentId);
    return yield* SubscriptionRef.get(supervisor.state);
  });
  const stateChanges = (environmentId: EnvironmentId) =>
    followStream(
      environmentId,
      Stream.unwrap(
        EnvironmentSupervisor.EnvironmentSupervisor.pipe(
          Effect.map((supervisor) => SubscriptionRef.changes(supervisor.state)),
        ),
      ),
    );

  yield* Effect.addFinalizer(() =>
    SubscriptionRef.get(serviceScopes).pipe(
      Effect.flatMap((current) =>
        Effect.forEach(current.values(), (lease) => Scope.close(lease.scope, Exit.void), {
          concurrency: "unbounded",
          discard: true,
        }),
      ),
    ),
  );
  yield* connectivity.changes.pipe(
    Stream.runForEach((status) => SubscriptionRef.set(networkStatus, status)),
    Effect.forkScoped,
  );

  const setCompatibility = Effect.fn("EnvironmentRegistry.setCompatibility")(function* (
    environmentId: EnvironmentId,
    error: ConnectionBlockedError | null,
  ) {
    yield* withLeaseLock(
      environmentId,
      Effect.gen(function* () {
        const entry = (yield* SubscriptionRef.get(entries)).get(environmentId);
        if (
          entry === undefined ||
          (entry.unsupportedReason === (error?.message ?? undefined) &&
            entry.serverUpdateRequired === (error?.serverUpdateRequired ?? undefined))
        )
          return;
        const {
          unsupportedReason: _previousReason,
          serverUpdateRequired: _previousUpdateRequired,
          ...rest
        } = entry;
        // Compatibility pauses connections without changing the user's saved on/off choice.
        const next: ConnectionCatalogEntry =
          error === null
            ? rest
            : {
                ...rest,
                unsupportedReason: error.message,
                ...(error.serverUpdateRequired === true ? { serverUpdateRequired: true } : {}),
              };
        const lease = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
        yield* SubscriptionRef.update(entries, (current) =>
          new Map(current).set(environmentId, next),
        );
        if (lease !== undefined) {
          yield* SubscriptionRef.update(serviceScopes, (current) =>
            new Map(current).set(environmentId, { ...lease, entry: next }),
          );
          if (error !== null) yield* lease.supervisor.disconnect;
          else if (next.enabled && (yield* isInActiveDemand(environmentId))) {
            yield* lease.supervisor.connect;
          }
        }
      }),
    );
  });

  const setActiveDemand: NonNullable<EnvironmentRegistry["Service"]["setActiveDemand"]> =
    Effect.fn("EnvironmentRegistry.setActiveDemand")(function* (patch) {
      yield* Ref.update(activeDemand, (current) => mergeActiveConnectionDemand(current, patch));
      const activeIds = yield* currentActiveDemandIds;
      if (activeIds === null) return;
      const currentScopes = yield* SubscriptionRef.get(serviceScopes);
      const evictedIds = [...currentScopes.keys()].filter((id) => !activeIds.has(id));
      yield* Effect.forEach(
        evictedIds,
        (environmentId) =>
          withLeaseLock(
            environmentId,
            Effect.gen(function* () {
              const lease = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
              if (lease !== undefined) {
                // On a supervisor that is already not wanted this signals nothing (supervisor.ts `disconnect`).
                yield* lease.supervisor.disconnect;
                // No session to release: every machine outside the demand set is evicted again on each demand
                // change, and almost all of them were disconnected long ago.
                if (Option.isNone(yield* SubscriptionRef.get(lease.supervisor.session))) return;
                // Wait briefly for the evicted supervisor to release its session before
                // connecting the newly demanded environment so we do not race socket caps.
                yield* Stream.concat(
                  Stream.fromEffect(SubscriptionRef.get(lease.supervisor.session)),
                  SubscriptionRef.changes(lease.supervisor.session),
                ).pipe(
                  Stream.filter(Option.isNone),
                  Stream.runHead,
                  Effect.timeoutOption("500 millis"),
                  Effect.asVoid,
                );
              }
            }),
          ),
        { concurrency: "unbounded", discard: true },
      );
      yield* Effect.forEach(
        activeIds,
        (environmentId) =>
          withLeaseLock(
            environmentId,
            Effect.gen(function* () {
              const entry = (yield* SubscriptionRef.get(entries)).get(environmentId);
              if (
                entry === undefined ||
                !entry.enabled ||
                entry.unsupportedReason !== undefined
              ) {
                return;
              }
              const existing = (yield* SubscriptionRef.get(serviceScopes)).get(environmentId);
              if (existing !== undefined && Equal.equals(existing.entry, entry)) {
                if (!(yield* SubscriptionRef.get(existing.supervisor.state)).desired) {
                  yield* existing.supervisor.connect;
                }
                return;
              }
              if (existing !== undefined) {
                yield* closeServiceScope(environmentId);
              }
              yield* createServiceScope(entry);
            }),
          ),
        { concurrency: "unbounded", discard: true },
      );
    }, demandLock.withPermits(1));

  return EnvironmentRegistry.of({
    entries,
    networkStatus,
    start,
    register,
    registerPlatform,
    registerPen,
    assertKnownAddress,
    reconcilePlatform,
    remove,
    removeRoute,
    reorderRoutes,
    removeRelayEnvironments,
    retryNow,
    checkNow,
    reconnect,
    setEnabled,
    setCompatibility,
    setActiveDemand,
    activeDemandIds: currentActiveDemandIds,
    state,
    stateChanges,
    run,
    runStream,
    followStream,
  });
});

/** @public */
export const make = makeWithOptions();

export const layerWithOptions = (options: EnvironmentRegistryOptions = {}) =>
  Layer.effect(EnvironmentRegistry, makeWithOptions(options));

export const layer = layerWithOptions();
