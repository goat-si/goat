// @effect-diagnostics nodeBuiltinImport:off -- Pen phone runtime generates keys and resolves the pen executable.
import * as NodeCrypto from "node:crypto";

import {
  AuthOrchestrationReadScope,
  type AuthEnvironmentScope,
  type AuthSessionId,
  type ServerPenClientEndpoint,
} from "@goat/contracts";
import { decodeKey32 } from "@goat/pen-protocol/service";
import { penStateDir } from "@goat/pen-protocol/snapshot";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";

import type { PenClientConnection, PenPairingConnection } from "../auth/connectionContext.ts";
import {
  PEN_CLIENT_SIGN_PUB_PREFIX,
  PEN_CLIENT_SUBJECT,
  PEN_SESSION_MAX_TTL,
} from "../auth/sessionBinding.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as SessionStore from "../auth/SessionStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as AuthSessions from "../persistence/AuthSessions.ts";
import * as PenListener from "./PenListener.ts";
import { PenMembershipWatch } from "./PenMembershipWatch.ts";
import {
  cleanLabel,
  encodePersistedClients,
  findPenExecutable,
  MAX_PEN_PHONE_CLIENTS,
  nodeIdOf,
  normalizeClientScopes,
  parsePersistedClients,
  PEN_DAEMON_MAX_CLIENTS,
  PEN_PHONE_CLIENTS_SECRET,
  PenPhoneError,
  REGISTRATION_RETRY_DELAY,
  resolveSnapshotRelays,
  sameEndpoint,
  type EnrollPenClientResult,
  type IssuedPenClientSession,
  type MintedPairInvite,
  type PairResultResponse,
  type PenPhoneClientPrincipalKind,
  type PenPhoneClientSummary,
  type PersistedPhoneClient,
  type SubmitPairResponse,
} from "./penPhoneClients.ts";
import {
  makePenPhonePairing,
  settlePairInvite,
  type PendingPairInvite,
} from "./penPhonePairing.ts";
import { checkPenPlatform, type PlatformProbe } from "./penPlatformGate.ts";
import { PenRegistrar, type PenRegistration } from "./PenRegistrar.ts";
import { MainHttpServer } from "./PenRuntime.ts";

export {
  findPenExecutable,
  MAX_PEN_PHONE_CLIENTS,
  PAIR_INVITE_TTL,
  PAIR_RESULT_HOLD,
  PEN_DAEMON_MAX_CLIENTS,
  PEN_PHONE_CLIENTS_SECRET,
  PenPhoneError,
  REGISTRATION_RETRY_DELAY,
  type EnrollPenClientResult,
  type IssuedPenClientSession,
  type MintedPairInvite,
  type PairResultResponse,
  type PenPhoneClientPrincipalKind,
  type PenPhoneClientSummary,
  type PersistedPhoneClient,
  type SubmitPairResponse,
} from "./penPhoneClients.ts";

export class PenPhoneRuntime extends Context.Service<
  PenPhoneRuntime,
  {
    readonly endpoint: Effect.Effect<ServerPenClientEndpoint | undefined>;
    /** Emits the current endpoint first, then every subsequent change. */
    readonly changes: Stream.Stream<ServerPenClientEndpoint | undefined>;
    readonly listenerPort: Effect.Effect<number | undefined>;
    readonly listClients: () => Effect.Effect<ReadonlyArray<PenPhoneClientSummary>>;
    readonly revokeClient: (deviceId: string) => Effect.Effect<boolean, PenPhoneError>;
    readonly revokeClientForCaller: (
      deviceId: string,
      caller: {
        readonly canRevokeAny: boolean;
        readonly sessionId: AuthSessionId;
      },
    ) => Effect.Effect<boolean, PenPhoneError>;
    readonly enrollClient: (input: {
      readonly noisePub: string;
      readonly label?: string;
      readonly replacesDeviceId?: string;
      readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
      readonly principalKind: PenPhoneClientPrincipalKind;
      readonly enrolledBySessionId?: AuthSessionId | null;
      readonly canReplace?: boolean;
    }) => Effect.Effect<EnrollPenClientResult, PenPhoneError>;
    readonly issueClientSession: (
      connection: PenClientConnection,
    ) => Effect.Effect<IssuedPenClientSession, PenPhoneError>;
    readonly mintPairInvite: () => Effect.Effect<MintedPairInvite, PenPhoneError>;
    readonly submitPair: (
      connection: PenPairingConnection,
      input: { readonly label: string },
    ) => Effect.Effect<SubmitPairResponse>;
    readonly awaitPairResult: (
      connection: PenPairingConnection,
    ) => Effect.Effect<PairResultResponse>;
    readonly approvePair: (input: {
      readonly inviteId: string;
      readonly sas: string;
      readonly scopes?: ReadonlyArray<AuthEnvironmentScope>;
      readonly canReplace?: boolean;
    }) => Effect.Effect<
      { readonly deviceId: string; readonly environmentId: string; readonly label: string },
      PenPhoneError
    >;
    readonly declinePair: (input: {
      readonly inviteId: string;
    }) => Effect.Effect<{ readonly declined: true }, PenPhoneError>;
  }
>()("goat/pen/PenPhoneRuntime") {}

interface LivePhoneState {
  readonly generation: number;
  readonly meshId: string;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  relays: ReadonlyArray<string>;
  readonly port: number;
  readonly listener: PenListener.PenListener;
  readonly registration: PenRegistration;
  readonly scope: Scope.Closeable;
  clientGen: number;
}

const endpointOf = (live: LivePhoneState | undefined): ServerPenClientEndpoint | undefined =>
  live === undefined || live.relays.length === 0
    ? undefined
    : {
        nodeId: live.nodeId,
        serverNoisePub: live.serverNoisePub,
        relays: [...live.relays],
      };

const MAX_REGISTRATION_RETRIES = 3;

export interface PenPhoneRuntimeOptions {
  readonly penExecutable?: Effect.Effect<string | undefined>;
  readonly stateDir?: string;
  readonly probe?: PlatformProbe;
  readonly allowInDev?: boolean;
  readonly onStateChanged?: Effect.Effect<void>;
  readonly onClientsChanged?: Effect.Effect<void>;
  readonly onPairResultArmed?: Effect.Effect<void>;
  readonly listenerNonce?: () => Uint8Array;
}

export const make = Effect.fn("PenPhoneRuntime.make")(function* (
  options: PenPhoneRuntimeOptions = {},
) {
  const config = yield* ServerConfig.ServerConfig;
  const env = yield* HostProcess.Environment;
  const home = yield* HostProcess.HomeDirectory;
  const platform = yield* HostProcess.Platform;
  const fileSystem = yield* FileSystem.FileSystem;
  const secrets = yield* ServerSecretStore.ServerSecretStore;
  const sessions = yield* SessionStore.SessionStore;
  const authSessionRepository = yield* AuthSessions.AuthSessionRepository;
  const registrar = yield* PenRegistrar;
  const main = yield* MainHttpServer;
  const watch = yield* PenMembershipWatch;
  const serverEnvironment = yield* Effect.serviceOption(ServerEnvironment.ServerEnvironment);
  const environmentIdentity = yield* ServerEnvironment.ServerEnvironmentIdentity;
  const outerScope = yield* Effect.scope;

  const enabled =
    config.devUrl === undefined || env.GOAT_DEV_PEN_PHONE === "on" || options.allowInDev === true;
  const stateDir = options.stateDir ?? penStateDir(env, home);

  const initialClients = yield* secrets.get(PEN_PHONE_CLIENTS_SECRET).pipe(
    Effect.map(Option.match({ onNone: () => [], onSome: parsePersistedClients })),
    Effect.orElseSucceed(() => [] as Array<PersistedPhoneClient>),
  );
  const clientsRef = yield* Ref.make<ReadonlyArray<PersistedPhoneClient>>(initialClients);
  const liveRef = yield* Ref.make<LivePhoneState | undefined>(undefined);
  const generationRef = yield* Ref.make(0);
  const retryAttemptRef = yield* Ref.make(0);
  const inviteRef = yield* Ref.make<PendingPairInvite | undefined>(undefined);
  const lock = yield* Semaphore.make(1);
  const endpointPubSub = yield* PubSub.sliding<ServerPenClientEndpoint | undefined>(1);
  let lastPublishedEndpoint: ServerPenClientEndpoint | undefined = undefined;

  const publishEndpointIfChanged = Effect.gen(function* () {
    const next = endpointOf(yield* Ref.get(liveRef));
    if (sameEndpoint(lastPublishedEndpoint, next)) return;
    lastPublishedEndpoint = next;
    yield* PubSub.publish(endpointPubSub, next);
  });

  const notifyStateChanged = publishEndpointIfChanged.pipe(
    Effect.andThen(options.onStateChanged ?? Effect.void),
  );

  const resolveEnvironmentInfo = Effect.gen(function* () {
    if (Option.isSome(serverEnvironment)) {
      const descriptor = yield* serverEnvironment.value.getDescriptor;
      return {
        environmentId: String(descriptor.environmentId),
        label: descriptor.label,
      };
    }
    const environmentId = yield* environmentIdentity.getEnvironmentId;
    return {
      environmentId: String(environmentId),
      label: "GOAT",
    };
  });

  const revokeClientSessions = Effect.fn("PenPhoneRuntime.revokeClientSessions")(function* (
    deviceId: string,
  ) {
    const expectedSignPub = `${PEN_CLIENT_SIGN_PUB_PREFIX}${deviceId}`;
    const now = yield* DateTime.now;
    const rows = yield* authSessionRepository.listPenBound({ now }).pipe(
      Effect.mapError(
        () =>
          new PenPhoneError({
            code: "unavailable",
            message: "Could not list active phone client sessions for revocation.",
          }),
      ),
    );
    const matching = rows.filter((row) => row.signPub === expectedSignPub);
    yield* Effect.forEach(matching, (row) => sessions.revoke(row.sessionId)).pipe(
      Effect.mapError(
        () =>
          new PenPhoneError({
            code: "unavailable",
            message: "Could not revoke active phone client sessions.",
          }),
      ),
    );
  });

  const pushClientsToRegistration = Effect.fn("PenPhoneRuntime.pushClientsToRegistration")(
    function* (live: LivePhoneState, clients: ReadonlyArray<PersistedPhoneClient>) {
      if (live.registration.setClients === undefined) {
        return yield* new PenPhoneError({
          code: "unavailable",
          message: "Pen registration does not support v1.3 client management.",
        });
      }
      const nextGen = live.clientGen + 1;
      const daemonClients = clients
        .filter((client) => client.noisePub !== live.serverNoisePub)
        .slice(-PEN_DAEMON_MAX_CLIENTS)
        .map(({ id, noisePub }) => ({ id, noisePub }));
      yield* live.registration.setClients({ gen: nextGen, clients: daemonClients }).pipe(
        Effect.mapError(
          (error) =>
            new PenPhoneError({
              code: "unavailable",
              message: `Pen refused client sync: ${error.reason}`,
            }),
        ),
      );
      live.clientGen = nextGen;
    },
  );

  const teardownLocked = Effect.fn("PenPhoneRuntime.teardownLocked")(function* (reason: string) {
    yield* Ref.update(generationRef, (current) => current + 1);
    const previous = yield* Ref.getAndSet(liveRef, undefined);
    const invite = yield* Ref.getAndSet(inviteRef, undefined);
    yield* settlePairInvite(invite, { status: 409, reason });
    if (previous !== undefined) {
      yield* Scope.close(previous.scope, Exit.void);
    }
  });

  const scheduleRegistrationRetry: (expectedGeneration: number) => Effect.Effect<void> = Effect.fn(
    "PenPhoneRuntime.scheduleRegistrationRetry",
  )(
    function* (expectedGeneration: number): Effect.fn.Return<void> {
      const attempt = yield* Ref.getAndUpdate(retryAttemptRef, (current) => current + 1);
      if (attempt >= MAX_REGISTRATION_RETRIES) return;
      const delayMs = Duration.toMillis(REGISTRATION_RETRY_DELAY) * 2 ** attempt;
      yield* Effect.sleep(Duration.millis(delayMs));
      if ((yield* Ref.get(generationRef)) !== expectedGeneration) return;
      const currentView = yield* watch.current;
      if (currentView.kind !== "ready") return;
      yield* lock.withPermits(1)(
        Effect.gen(function* () {
          if ((yield* Ref.get(generationRef)) !== expectedGeneration) return;
          yield* reconcileViewLocked(currentView);
          if ((yield* Ref.get(liveRef)) === undefined) {
            const nextGen = yield* Ref.get(generationRef);
            yield* scheduleRegistrationRetry(nextGen);
          }
        }),
      );
    },
    Effect.forkIn(outerScope),
    Effect.asVoid,
  );

  const teardownGenerationLater = (
    expectedGeneration: number,
    reason: string,
    retryOnLoss = false,
  ): Effect.Effect<void> =>
    lock
      .withPermits(1)(
        Effect.gen(function* () {
          const current = yield* Ref.get(liveRef);
          if (current?.generation === expectedGeneration) {
            yield* teardownLocked(reason);
            const postTeardownGen = yield* Ref.get(generationRef);
            yield* notifyStateChanged;
            if (retryOnLoss) {
              yield* scheduleRegistrationRetry(postTeardownGen);
            }
          }
        }),
      )
      .pipe(Effect.forkIn(outerScope), Effect.asVoid);

  const reconcileViewLocked: (
    view: Effect.Success<PenMembershipWatch["Service"]["current"]>,
  ) => Effect.Effect<void> = Effect.fn("PenPhoneRuntime.reconcileViewLocked")(function* (
    view: Effect.Success<PenMembershipWatch["Service"]["current"]>,
  ): Effect.fn.Return<void> {
    if (!enabled || stateDir === undefined) {
      yield* teardownLocked("Pen phone service is disabled.");
      yield* notifyStateChanged;
      return;
    }
    if (view.kind !== "ready") {
      yield* teardownLocked("Pen membership is not ready.");
      yield* notifyStateChanged;
      return;
    }
    const meshId = view.snapshot.mesh;
    const nodeId = view.snapshot.self;
    const selfMember = view.snapshot.members.find((member) => member.nodeId === nodeId);
    const serverNoisePub = selfMember?.noisePub;
    if (serverNoisePub === undefined || decodeKey32(serverNoisePub) === null) {
      yield* teardownLocked("Pen self member noise key is unavailable.");
      yield* notifyStateChanged;
      return;
    }
    const relays = resolveSnapshotRelays(view.snapshot.relays);
    if (relays.length === 0) {
      yield* teardownLocked("Pen relays are unavailable.");
      yield* notifyStateChanged;
      return;
    }
    const existing = yield* Ref.get(liveRef);
    if (
      existing !== undefined &&
      existing.meshId === meshId &&
      existing.nodeId === nodeId &&
      existing.serverNoisePub === serverNoisePub
    ) {
      existing.relays = relays;
      yield* notifyStateChanged;
      return;
    }

    yield* teardownLocked("Pen membership changed.");

    const executablePath =
      options.penExecutable !== undefined
        ? yield* options.penExecutable
        : yield* findPenExecutable({
            fileSystem,
            env,
            homeDirectory: home,
            platform,
          });
    if (executablePath === undefined) {
      yield* notifyStateChanged;
      return;
    }

    const root = { executablePath, stateDir, meshId, nodeId };
    const initialVerdict = yield* checkPenPlatform(root, options.probe);
    if (!initialVerdict.ok) {
      yield* Effect.logDebug("Pen phone runtime refused by platform gate", {
        reason: initialVerdict.reason,
      });
      yield* notifyStateChanged;
      return;
    }

    const scope = yield* Scope.make();
    const currentGen = yield* Ref.updateAndGet(generationRef, (value) => value + 1);
    const key = NodeCrypto.randomBytes(32);

    const started = yield* Effect.gen(function* () {
      const mainServer = yield* Deferred.await(main.server);
      const listener = yield* PenListener.make({
        mode: "phone",
        pin: { key, meshId, nodeId },
        generation: currentGen,
        mainServer,
        admitAccept: checkPenPlatform(root, options.probe).pipe(Effect.map((result) => result.ok)),
        onUnsafe: teardownGenerationLater(currentGen, "The Pen paths are no longer safe."),
        ...(options.listenerNonce === undefined ? {} : { nonce: options.listenerNonce }),
      });
      const beforeSpawn = yield* checkPenPlatform(root, options.probe);
      if (!beforeSpawn.ok) {
        return yield* Effect.fail(beforeSpawn.reason);
      }
      const registration = yield* registrar.register({
        executablePath,
        stateDir,
        port: listener.port,
        key,
      });
      const liveState: LivePhoneState = {
        generation: currentGen,
        meshId,
        nodeId,
        serverNoisePub,
        relays,
        port: listener.port,
        listener,
        registration,
        scope,
        clientGen: 0,
      };
      const clients = yield* Ref.get(clientsRef);
      yield* pushClientsToRegistration(liveState, clients);
      yield* Deferred.await(registration.lost).pipe(
        Effect.andThen(
          Effect.suspend(() => {
            if (registration.wasReplaced?.() === true) {
              return Effect.logInfo(
                "Pen phone registration was replaced by another GOAT server; staying inactive until membership changes.",
              ).pipe(
                Effect.andThen(
                  teardownGenerationLater(
                    currentGen,
                    "Pen phone registration was replaced by another GOAT server.",
                    false,
                  ),
                ),
              );
            }
            return teardownGenerationLater(
              currentGen,
              "Pen no longer holds GOAT's phone registration.",
              true,
            );
          }),
        ),
        Effect.forkScoped,
      );
      return liveState;
    }).pipe(
      Scope.provide(scope),
      Effect.catch((error) =>
        Scope.close(scope, Exit.void).pipe(
          Effect.andThen(
            Effect.logDebug("Pen phone runtime failed to start", {
              reason: String(error),
            }),
          ),
          Effect.as(undefined),
        ),
      ),
    );

    if (started !== undefined) {
      yield* Ref.set(liveRef, started);
    }
    yield* notifyStateChanged;
  });

  const reconcileView = (view: Effect.Success<PenMembershipWatch["Service"]["current"]>) =>
    lock.withPermits(1)(
      Ref.set(retryAttemptRef, 0).pipe(Effect.andThen(reconcileViewLocked(view))),
    );

  if (enabled) {
    yield* watch.changes.pipe(Stream.runForEach(reconcileView), Effect.forkScoped);
  }

  yield* Effect.addFinalizer(() => lock.withPermits(1)(teardownLocked("GOAT is stopping.")));

  const enrollClientLocked = Effect.fn("PenPhoneRuntime.enrollClientLocked")(function* (input: {
    readonly noisePub: string;
    readonly label?: string;
    readonly replacesDeviceId?: string;
    readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
    readonly principalKind: PenPhoneClientPrincipalKind;
    readonly enrolledBySessionId?: AuthSessionId | null;
    readonly canReplace?: boolean;
  }) {
    const keyBytes = decodeKey32(input.noisePub);
    if (keyBytes === null) {
      return yield* new PenPhoneError({
        code: "invalid_request",
        message: "noisePub must be a canonical 43-character base64url 32-byte key.",
      });
    }
    const grantedScopes = normalizeClientScopes(input.scopes);
    if (grantedScopes.length === 0 || !grantedScopes.includes(AuthOrchestrationReadScope)) {
      return yield* new PenPhoneError({
        code: "forbidden",
        message: "Enrolling a phone client requires at least orchestration:read scope.",
      });
    }
    if (
      input.replacesDeviceId !== undefined &&
      !(input.principalKind === "person" && input.canReplace === true)
    ) {
      return yield* new PenPhoneError({
        code: "forbidden",
        message:
          "Replacing an enrolled phone client requires a person session with settings:write.",
      });
    }
    const label = cleanLabel(input.label);
    const live = yield* Ref.get(liveRef);
    if (live === undefined) {
      return yield* new PenPhoneError({
        code: "unavailable",
        message: "Pen phone service is not active on this server.",
      });
    }
    if (input.noisePub === live.serverNoisePub) {
      return yield* new PenPhoneError({
        code: "invalid_request",
        message: "The server's own Noise key cannot be enrolled as a phone client.",
      });
    }
    const current = yield* Ref.get(clientsRef);
    const existing = current.find((client) => client.noisePub === input.noisePub);
    const enrolledBySessionId = input.enrolledBySessionId ?? null;
    let deviceId: string;
    let nextClients: Array<PersistedPhoneClient>;
    let replacedDeviceId: string | undefined;
    if (existing !== undefined) {
      const coversExistingScopes = existing.scopes.every((scope) => grantedScopes.includes(scope));
      const coversExistingPrincipal =
        existing.principalKind !== "person" || input.principalKind === "person";
      const canOverwriteExisting =
        (coversExistingScopes && coversExistingPrincipal) ||
        (input.principalKind === "person" && input.canReplace === true);
      if (!canOverwriteExisting) {
        return yield* new PenPhoneError({
          code: "forbidden",
          message: "A lower-privileged session cannot overwrite an existing phone client.",
        });
      }
      deviceId = existing.id;
      const withoutTarget = current.filter((client) => {
        if (client.noisePub === input.noisePub) return false;
        if (input.replacesDeviceId !== undefined && client.id === input.replacesDeviceId) {
          replacedDeviceId = client.id;
          return false;
        }
        return true;
      });
      nextClients = [
        ...withoutTarget,
        {
          ...existing,
          label,
          scopes: grantedScopes,
          principalKind: input.principalKind,
          enrolledBySessionId,
        },
      ];
    } else {
      const withoutReplaced =
        input.replacesDeviceId !== undefined
          ? current.filter((client) => {
              if (client.id === input.replacesDeviceId) {
                replacedDeviceId = client.id;
                return false;
              }
              return true;
            })
          : [...current];
      if (withoutReplaced.length >= MAX_PEN_PHONE_CLIENTS) {
        return yield* new PenPhoneError({
          code: "clients_full",
          message: `At most ${MAX_PEN_PHONE_CLIENTS} phone clients can be enrolled.`,
        });
      }
      deviceId = nodeIdOf(keyBytes);
      const now = yield* DateTime.now;
      nextClients = [
        ...withoutReplaced,
        {
          id: deviceId,
          noisePub: input.noisePub,
          label,
          scopes: grantedScopes,
          principalKind: input.principalKind,
          enrolledBySessionId,
          createdAt: DateTime.formatIso(DateTime.toUtc(now)),
        },
      ];
    }
    yield* secrets.set(PEN_PHONE_CLIENTS_SECRET, encodePersistedClients(nextClients)).pipe(
      Effect.mapError(
        () =>
          new PenPhoneError({
            code: "unavailable",
            message: "Could not persist paired phone client.",
          }),
      ),
    );
    yield* pushClientsToRegistration(live, nextClients).pipe(
      Effect.tapError(() =>
        secrets.set(PEN_PHONE_CLIENTS_SECRET, encodePersistedClients(current)).pipe(Effect.ignore),
      ),
    );
    yield* Ref.set(clientsRef, nextClients);
    if (replacedDeviceId !== undefined && replacedDeviceId !== deviceId) {
      yield* revokeClientSessions(replacedDeviceId).pipe(Effect.ignore);
      yield* live.listener.closeClient(replacedDeviceId);
    }
    yield* options.onClientsChanged ?? Effect.void;
    return {
      deviceId,
      nodeId: live.nodeId,
      serverNoisePub: live.serverNoisePub,
      relays: [...live.relays],
    };
  });

  const enrollClient: PenPhoneRuntime["Service"]["enrollClient"] = (input) =>
    lock.withPermits(1)(enrollClientLocked(input));

  const revokeClientLocked = Effect.fn("PenPhoneRuntime.revokeClientLocked")(function* (
    deviceId: string,
    exceptConnectionId?: string,
  ) {
    const current = yield* Ref.get(clientsRef);
    const existing = current.find((client) => client.id === deviceId);
    if (existing === undefined) return false;
    const nextClients = current.filter((client) => client.id !== deviceId);
    yield* secrets.set(PEN_PHONE_CLIENTS_SECRET, encodePersistedClients(nextClients)).pipe(
      Effect.mapError(
        () =>
          new PenPhoneError({
            code: "unavailable",
            message: "Could not persist revoked phone client list.",
          }),
      ),
    );
    yield* Ref.set(clientsRef, nextClients);
    const live = yield* Ref.get(liveRef);
    if (live !== undefined) {
      yield* pushClientsToRegistration(live, nextClients).pipe(
        Effect.catch(() =>
          teardownLocked("Pen refused client revocation sync.").pipe(
            Effect.andThen(Ref.set(retryAttemptRef, 0)),
            Effect.andThen(Ref.get(generationRef)),
            Effect.tap(() => notifyStateChanged),
            Effect.flatMap((postTeardownGen) => scheduleRegistrationRetry(postTeardownGen)),
          ),
        ),
      );
    }
    yield* revokeClientSessions(deviceId).pipe(
      Effect.ensuring(
        live !== undefined ? live.listener.closeClient(deviceId, exceptConnectionId) : Effect.void,
      ),
    );
    yield* options.onClientsChanged ?? Effect.void;
    return true;
  });

  const revokeClient: PenPhoneRuntime["Service"]["revokeClient"] = Effect.fn(
    "PenPhoneRuntime.revokeClient",
  )(function* (deviceId) {
    return yield* lock.withPermits(1)(revokeClientLocked(deviceId));
  });

  const revokeClientForCaller: PenPhoneRuntime["Service"]["revokeClientForCaller"] = Effect.fn(
    "PenPhoneRuntime.revokeClientForCaller",
  )(function* (deviceId, caller) {
    return yield* lock.withPermits(1)(
      Effect.gen(function* () {
        if (!caller.canRevokeAny) {
          const current = yield* Ref.get(clientsRef);
          const existing = current.find((client) => client.id === deviceId);
          if (existing === undefined || existing.enrolledBySessionId !== caller.sessionId) {
            return yield* new PenPhoneError({
              code: "forbidden",
              message:
                "Only the session that enrolled this phone client or an admin session can revoke it.",
            });
          }
        }
        return yield* revokeClientLocked(deviceId);
      }),
    );
  });

  const handleRevocationEvent = Effect.fn("PenPhoneRuntime.handleRevocationEvent")(function* (
    event: SessionStore.SessionRevocationEvent,
  ) {
    const current = yield* Ref.get(clientsRef);
    if (event.kind === "session") {
      const deviceIds = new Set<string>();
      if (event.penBindingSignPub?.startsWith(PEN_CLIENT_SIGN_PUB_PREFIX)) {
        deviceIds.add(event.penBindingSignPub.slice(PEN_CLIENT_SIGN_PUB_PREFIX.length));
      }
      for (const client of current) {
        if (client.enrolledBySessionId === event.sessionId) {
          deviceIds.add(client.id);
        }
      }
      for (const deviceId of deviceIds) {
        yield* revokeClient(deviceId).pipe(Effect.ignore);
      }
      return;
    }
    for (const client of current) {
      if (client.enrolledBySessionId !== event.keepSessionId) {
        yield* revokeClient(client.id).pipe(Effect.ignore);
      }
    }
  });

  if (sessions.revocations !== undefined) {
    yield* sessions.revocations.pipe(
      Stream.runForEach(handleRevocationEvent),
      Effect.forkScoped({ startImmediately: true }),
    );
  }

  const issueClientSession: PenPhoneRuntime["Service"]["issueClientSession"] = Effect.fn(
    "PenPhoneRuntime.issueClientSession",
  )(function* (connection) {
    return yield* lock.withPermits(1)(
      Effect.gen(function* () {
        if (!connection.alive()) {
          return yield* new PenPhoneError({
            code: "forbidden",
            message: "This Pen connection has ended.",
          });
        }
        const live = yield* Ref.get(liveRef);
        if (
          live === undefined ||
          live.generation !== connection.generation ||
          connection.client.meshId !== live.meshId ||
          connection.client.self !== live.nodeId
        ) {
          return yield* new PenPhoneError({
            code: "forbidden",
            message: "This Pen connection is not current.",
          });
        }
        const clients = yield* Ref.get(clientsRef);
        const enrolled = clients.find(
          (client) =>
            client.id === connection.client.clientId &&
            client.noisePub === connection.client.noisePub,
        );
        if (enrolled === undefined) {
          return yield* new PenPhoneError({
            code: "forbidden",
            message: "This phone client is not enrolled.",
          });
        }
        if (enrolled.enrolledBySessionId !== null) {
          const enrollingSession = yield* authSessionRepository
            .getById({ sessionId: enrolled.enrolledBySessionId })
            .pipe(
              Effect.mapError(
                () =>
                  new PenPhoneError({
                    code: "unavailable",
                    message: "Could not verify the session that enrolled this phone client.",
                  }),
              ),
            );
          const now = yield* DateTime.now;
          if (
            Option.isNone(enrollingSession) ||
            enrollingSession.value.revokedAt !== null ||
            enrollingSession.value.expiresAt.epochMilliseconds <= now.epochMilliseconds
          ) {
            yield* revokeClientLocked(enrolled.id, connection.connectionId).pipe(Effect.ignore);
            return yield* new PenPhoneError({
              code: "forbidden",
              message: "The session that enrolled this phone client is no longer active.",
            });
          }
        }
        const issued = yield* sessions
          .issue({
            subject: PEN_CLIENT_SUBJECT,
            method: "bearer-access-token",
            scopes: [...enrolled.scopes],
            principalKind: enrolled.principalKind,
            penBinding: {
              meshId: connection.client.meshId,
              nodeId: connection.client.self,
              signPub: `${PEN_CLIENT_SIGN_PUB_PREFIX}${connection.client.clientId}`,
              noisePub: connection.client.noisePub,
            },
            ttl: PEN_SESSION_MAX_TTL,
            client: {
              label: enrolled.label,
              deviceType: "mobile",
            },
          })
          .pipe(
            Effect.mapError(
              () =>
                new PenPhoneError({
                  code: "unavailable",
                  message: "Could not issue phone client session.",
                }),
            ),
          );
        const environment = yield* resolveEnvironmentInfo;
        return {
          token: issued.token,
          expiresAt: DateTime.formatIso(DateTime.toUtc(issued.expiresAt)),
          scopes: issued.scopes,
          environmentId: environment.environmentId,
          label: environment.label,
        };
      }),
    );
  });

  const pairing = makePenPhonePairing({
    getLive: Ref.get(liveRef),
    inviteRef,
    resolveEnvironmentInfo,
    enrollClient,
    ...(options.onPairResultArmed === undefined
      ? {}
      : { onPairResultArmed: options.onPairResultArmed }),
  });

  return PenPhoneRuntime.of({
    endpoint: Ref.get(liveRef).pipe(Effect.map(endpointOf)),
    changes: Stream.unwrap(
      Effect.gen(function* () {
        const subscription = yield* PubSub.subscribe(endpointPubSub);
        const initial = endpointOf(yield* Ref.get(liveRef));
        return Stream.concat(Stream.make(initial), Stream.fromSubscription(subscription));
      }),
    ),
    listenerPort: Ref.get(liveRef).pipe(Effect.map((live) => live?.port)),
    listClients: Effect.fn("PenPhoneRuntime.listClients")(() => Ref.get(clientsRef)),
    revokeClient,
    revokeClientForCaller,
    enrollClient,
    issueClientSession,
    ...pairing,
  });
});

export const layer = Layer.effect(PenPhoneRuntime, make());

/** Optional Pen client endpoint field for ServerConfig; empty object when unavailable. */
export const optionalClientEndpointField: Effect.Effect<{
  readonly penClientEndpoint?: ServerPenClientEndpoint;
}> = Effect.serviceOption(PenPhoneRuntime).pipe(
  Effect.flatMap(
    Option.match({
      onNone: () => Effect.succeed({}),
      onSome: (runtime) =>
        runtime.endpoint.pipe(
          Effect.map((penClientEndpoint) =>
            penClientEndpoint === undefined ? {} : { penClientEndpoint },
          ),
        ),
    }),
  ),
);

/** Optional Pen client endpoint change stream for live ServerConfig subscribers. */
export const optionalClientEndpointChanges: Stream.Stream<ServerPenClientEndpoint | undefined> =
  Stream.unwrap(
    Effect.serviceOption(PenPhoneRuntime).pipe(
      Effect.map(
        Option.match({
          onNone: () => Stream.empty,
          onSome: (runtime) => runtime.changes,
        }),
      ),
    ),
  );
