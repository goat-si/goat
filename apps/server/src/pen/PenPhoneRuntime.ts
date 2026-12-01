// @effect-diagnostics nodeBuiltinImport:off -- Pen phone runtime generates keys and resolves the pen executable.
import * as NodeCrypto from "node:crypto";
import * as NodePath from "node:path";

import {
  AuthStandardClientScopes,
  type AuthEnvironmentScope,
  type ServerPenClientEndpoint,
} from "@goat/contracts";
import {
  DEFAULT_PEN_RELAYS,
  encodePairQr,
  normalizeRelayOrigin,
  pairingCode,
  serviceInviteId,
  servicePsk,
} from "@goat/pen-protocol/client/pairing";
import { base32, isNodeId } from "@goat/pen-protocol/identity";
import { decodeKey32, encodeKey32 } from "@goat/pen-protocol/service";
import { penStateDir } from "@goat/pen-protocol/snapshot";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Data from "effect/Data";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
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
import { PEN_SERVICE_NAME } from "./penHandshake.ts";
import * as PenListener from "./PenListener.ts";
import { PenMembershipWatch } from "./PenMembershipWatch.ts";
import { PenRegistrar, type PenRegistration } from "./PenRegistrar.ts";
import { MainHttpServer } from "./PenRuntime.ts";

export const PEN_PHONE_CLIENTS_SECRET = "pen-phone-clients-v1";
export const MAX_PERSISTED_CLIENTS = 64;
/** Pen daemon's service.clients op accepts at most 8 clients (CONTRACT.md "Ops on the registration"). */
export const PEN_DAEMON_MAX_CLIENTS = 8;
export const PAIR_INVITE_TTL = Duration.minutes(5);
export const PAIR_RESULT_HOLD = Duration.seconds(25);
const MAX_LABEL_LENGTH = 80;

export interface PersistedPhoneClient {
  readonly id: string;
  readonly noisePub: string;
  readonly label: string;
  readonly createdAt: string;
}

export interface EnrollPenClientResult {
  readonly deviceId: string;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
}

export interface IssuedPenClientSession {
  readonly token: string;
  readonly expiresAt: string;
  readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
  readonly environmentId: string;
  readonly label: string;
}

export interface MintedPairInvite {
  readonly inviteId: string;
  readonly expiresAt: string;
  readonly expiresAtSeconds: number;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly pairUrl: string;
}

export type SubmitPairResponse =
  | { readonly status: 202 }
  | { readonly status: 409; readonly reason: string };

export type PairResultResponse =
  | { readonly status: 204 }
  | {
      readonly status: 200;
      readonly deviceId: string;
      readonly environmentId: string;
      readonly label: string;
    }
  | { readonly status: 409; readonly reason: string };

export class PenPhoneError extends Data.TaggedError("PenPhoneError")<{
  readonly code: "invalid_request" | "unavailable" | "conflict" | "not_found" | "forbidden";
  readonly message: string;
}> {}

export class PenPhoneRuntime extends Context.Service<
  PenPhoneRuntime,
  {
    readonly endpoint: Effect.Effect<ServerPenClientEndpoint | undefined>;
    readonly listenerPort: Effect.Effect<number | undefined>;
    readonly listClients: Effect.Effect<ReadonlyArray<PersistedPhoneClient>>;
    readonly enrollClient: (input: {
      readonly noisePub: string;
      readonly label?: string;
      readonly replacesDeviceId?: string;
    }) => Effect.Effect<EnrollPenClientResult, PenPhoneError>;
    readonly issueClientSession: (
      connection: PenClientConnection,
    ) => Effect.Effect<IssuedPenClientSession, PenPhoneError>;
    readonly mintPairInvite: () => Effect.Effect<MintedPairInvite, PenPhoneError>;
    readonly submitPair: (
      connection: PenPairingConnection,
      input: { readonly label: string; readonly replacesDeviceId?: string },
    ) => Effect.Effect<SubmitPairResponse>;
    readonly awaitPairResult: (
      connection: PenPairingConnection,
    ) => Effect.Effect<PairResultResponse>;
    readonly approvePair: (input: {
      readonly inviteId: string;
      readonly sas: string;
    }) => Effect.Effect<
      { readonly deviceId: string; readonly environmentId: string; readonly label: string },
      PenPhoneError
    >;
    readonly declinePair: (input: {
      readonly inviteId: string;
    }) => Effect.Effect<{ readonly declined: true }, PenPhoneError>;
  }
>()("goat/pen/PenPhoneRuntime") {}

type PairSettledOutcome =
  | {
      readonly status: 200;
      readonly deviceId: string;
      readonly environmentId: string;
      readonly label: string;
    }
  | { readonly status: 409; readonly reason: string };

interface PendingPairInvite {
  readonly id: string;
  readonly expiresAtMs: number;
  submission?: {
    readonly noisePub: string;
    readonly sas: string;
    readonly code: string;
    readonly label: string;
    readonly replacesDeviceId?: string;
  };
  outcome?: PairSettledOutcome;
  readonly settled: Deferred.Deferred<PairSettledOutcome>;
}

interface LivePhoneState {
  readonly generation: number;
  readonly meshId: string;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  relays: ReadonlyArray<string>;
  readonly port: number;
  readonly registration: PenRegistration;
  readonly scope: Scope.Closeable;
  clientGen: number;
}

const nodeIdOf = (keyBytes: Uint8Array): string =>
  base32(NodeCrypto.createHash("sha256").update(keyBytes).digest().subarray(0, 16));

const cleanLabel = (raw: string | undefined): string => {
  const trimmed = (raw ?? "").trim();
  return trimmed.length > 0 ? trimmed.slice(0, MAX_LABEL_LENGTH) : "Mobile";
};

const safeEqual = (left: string, right: string): boolean => {
  const a = Buffer.from(left, "utf8");
  const b = Buffer.from(right, "utf8");
  return a.length === b.length && NodeCrypto.timingSafeEqual(a, b);
};

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const parsePersistedClients = (raw: Uint8Array): Array<PersistedPhoneClient> => {
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw));
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const seenKeys = new Set<string>();
  const seenIds = new Set<string>();
  const valid: Array<PersistedPhoneClient> = [];
  for (const item of parsed) {
    if (!isPlainObject(item)) continue;
    const { id, noisePub, label, createdAt } = item;
    if (
      typeof id !== "string" ||
      !isNodeId(id) ||
      typeof noisePub !== "string" ||
      decodeKey32(noisePub) === null ||
      typeof label !== "string" ||
      typeof createdAt !== "string"
    ) {
      continue;
    }
    if (seenKeys.has(noisePub) || seenIds.has(id)) continue;
    seenKeys.add(noisePub);
    seenIds.add(id);
    valid.push({
      id,
      noisePub,
      label: cleanLabel(label),
      createdAt,
    });
  }
  return valid.slice(-MAX_PERSISTED_CLIENTS);
};

const encodePersistedClients = (clients: ReadonlyArray<PersistedPhoneClient>): Uint8Array =>
  new TextEncoder().encode(JSON.stringify(clients));

export const findPenExecutable = Effect.fn("PenPhoneRuntime.findPenExecutable")(function* (input: {
  readonly fileSystem: FileSystem.FileSystem;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly homeDirectory: string;
  readonly platform?: NodeJS.Platform;
}) {
  const pathEnv = input.env.PATH ?? "";
  const dirs = [
    ...pathEnv.split(NodePath.delimiter).filter((dir) => dir.length > 0),
    NodePath.join(input.homeDirectory, ".local", "bin"),
    "/opt/homebrew/bin",
    "/usr/local/bin",
  ];
  const names = input.platform === "win32" ? ["pen.exe", "pen"] : ["pen"];
  const checked = new Set<string>();
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = NodePath.join(dir, name);
      if (checked.has(candidate)) continue;
      checked.add(candidate);
      const info = yield* input.fileSystem.stat(candidate).pipe(Effect.option);
      if (Option.isNone(info) || info.value.type !== "File") continue;
      const ok = yield* input.fileSystem.access(candidate, { executable: true }).pipe(
        Effect.as(true),
        Effect.orElseSucceed(() => false),
      );
      if (ok) return candidate;
    }
  }
  return undefined;
});

const resolveSnapshotRelays = (
  relays: ReadonlyArray<{ readonly url: string }> | undefined,
): ReadonlyArray<string> => {
  const normalized: Array<string> = [];
  for (const entry of relays ?? []) {
    const origin = normalizeRelayOrigin(entry.url);
    if (origin !== null && !normalized.includes(origin)) {
      normalized.push(origin);
      if (normalized.length >= 8) break;
    }
  }
  return normalized.length > 0 ? normalized : [...DEFAULT_PEN_RELAYS];
};

export interface PenPhoneRuntimeOptions {
  readonly penExecutable?: Effect.Effect<string | undefined>;
  readonly stateDir?: string;
  readonly allowInDev?: boolean;
  readonly onStateChanged?: Effect.Effect<void>;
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
  const inviteRef = yield* Ref.make<PendingPairInvite | undefined>(undefined);
  const stateLock = yield* Semaphore.make(1);
  const clientsLock = yield* Semaphore.make(1);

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

  const settleInvite = Effect.fn("PenPhoneRuntime.settleInvite")(function* (
    invite: PendingPairInvite | undefined,
    outcome: PairSettledOutcome,
  ) {
    if (invite === undefined || invite.outcome !== undefined) return;
    invite.outcome = outcome;
    yield* Deferred.succeed(invite.settled, outcome);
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
    yield* settleInvite(invite, { status: 409, reason });
    if (previous !== undefined) {
      yield* Scope.close(previous.scope, Exit.void);
    }
  });

  const teardownGenerationLater = (expectedGeneration: number, reason: string) =>
    stateLock
      .withPermits(1)(
        Effect.gen(function* () {
          const current = yield* Ref.get(liveRef);
          if (current?.generation === expectedGeneration) {
            yield* teardownLocked(reason);
            if (options.onStateChanged !== undefined) yield* options.onStateChanged;
          }
        }),
      )
      .pipe(Effect.forkIn(outerScope), Effect.asVoid);

  const reconcileView = (view: Effect.Success<PenMembershipWatch["Service"]["current"]>) =>
    stateLock.withPermits(1)(
      Effect.gen(function* () {
        if (!enabled || stateDir === undefined) {
          yield* teardownLocked("Pen phone service is disabled.");
          if (options.onStateChanged !== undefined) yield* options.onStateChanged;
          return;
        }
        if (view.kind !== "ready") {
          yield* teardownLocked("Pen membership is not ready.");
          if (options.onStateChanged !== undefined) yield* options.onStateChanged;
          return;
        }
        const meshId = view.snapshot.mesh;
        const nodeId = view.snapshot.self;
        const selfMember = view.snapshot.members.find((member) => member.nodeId === nodeId);
        const serverNoisePub = selfMember?.noisePub;
        if (serverNoisePub === undefined || decodeKey32(serverNoisePub) === null) {
          yield* teardownLocked("Pen self member noise key is unavailable.");
          if (options.onStateChanged !== undefined) yield* options.onStateChanged;
          return;
        }
        const relays = resolveSnapshotRelays(view.snapshot.relays);
        const existing = yield* Ref.get(liveRef);
        if (
          existing !== undefined &&
          existing.meshId === meshId &&
          existing.nodeId === nodeId &&
          existing.serverNoisePub === serverNoisePub
        ) {
          existing.relays = relays;
          if (options.onStateChanged !== undefined) yield* options.onStateChanged;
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
          if (options.onStateChanged !== undefined) yield* options.onStateChanged;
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
            admitAccept: Effect.succeed(true),
            onUnsafe: Effect.void,
            ...(options.listenerNonce === undefined ? {} : { nonce: options.listenerNonce }),
          });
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
            registration,
            scope,
            clientGen: 0,
          };
          const clients = yield* Ref.get(clientsRef);
          yield* pushClientsToRegistration(liveState, clients);
          yield* Deferred.await(registration.lost).pipe(
            Effect.andThen(
              teardownGenerationLater(currentGen, "Pen no longer holds GOAT's phone registration."),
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
        if (options.onStateChanged !== undefined) yield* options.onStateChanged;
      }),
    );

  if (enabled) {
    yield* watch.changes.pipe(Stream.runForEach(reconcileView), Effect.forkScoped);
  }

  yield* Effect.addFinalizer(() => stateLock.withPermits(1)(teardownLocked("GOAT is stopping.")));

  const enrollClient: PenPhoneRuntime["Service"]["enrollClient"] = Effect.fn(
    "PenPhoneRuntime.enrollClient",
  )(function* (input) {
    const keyBytes = decodeKey32(input.noisePub);
    if (keyBytes === null) {
      return yield* new PenPhoneError({
        code: "invalid_request",
        message: "noisePub must be a canonical 43-character base64url 32-byte key.",
      });
    }
    const label = cleanLabel(input.label);
    return yield* clientsLock.withPermits(1)(
      Effect.gen(function* () {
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
        let deviceId: string;
        let nextClients: Array<PersistedPhoneClient>;
        if (existing !== undefined) {
          deviceId = existing.id;
          nextClients = [
            ...current.filter((client) => client.noisePub !== input.noisePub),
            { ...existing, label },
          ];
        } else {
          const withoutReplaced =
            input.replacesDeviceId !== undefined
              ? current.filter((client) => client.id !== input.replacesDeviceId)
              : [...current];
          if (withoutReplaced.length >= MAX_PERSISTED_CLIENTS) {
            return yield* new PenPhoneError({
              code: "conflict",
              message: `At most ${MAX_PERSISTED_CLIENTS} phone clients can be enrolled.`,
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
              createdAt: DateTime.formatIso(DateTime.toUtc(now)),
            },
          ];
        }
        yield* pushClientsToRegistration(live, nextClients);
        yield* secrets.set(PEN_PHONE_CLIENTS_SECRET, encodePersistedClients(nextClients)).pipe(
          Effect.mapError(
            () =>
              new PenPhoneError({
                code: "unavailable",
                message: "Could not persist paired phone client.",
              }),
          ),
        );
        yield* Ref.set(clientsRef, nextClients);
        return {
          deviceId,
          nodeId: live.nodeId,
          serverNoisePub: live.serverNoisePub,
          relays: [...live.relays],
        };
      }),
    );
  });

  const issueClientSession: PenPhoneRuntime["Service"]["issueClientSession"] = Effect.fn(
    "PenPhoneRuntime.issueClientSession",
  )(function* (connection) {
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
        client.id === connection.client.clientId && client.noisePub === connection.client.noisePub,
    );
    if (enrolled === undefined) {
      return yield* new PenPhoneError({
        code: "forbidden",
        message: "This phone client is not enrolled.",
      });
    }
    const issued = yield* sessions
      .issue({
        subject: PEN_CLIENT_SUBJECT,
        method: "bearer-access-token",
        scopes: [...AuthStandardClientScopes],
        principalKind: "person",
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
  });

  const mintPairInvite: PenPhoneRuntime["Service"]["mintPairInvite"] = Effect.fn(
    "PenPhoneRuntime.mintPairInvite",
  )(function* () {
    const live = yield* Ref.get(liveRef);
    if (live === undefined || live.registration.setInvite === undefined) {
      return yield* new PenPhoneError({
        code: "unavailable",
        message: "Pen phone service is not active on this server.",
      });
    }
    const serverNoisePubBytes = decodeKey32(live.serverNoisePub);
    if (serverNoisePubBytes === null) {
      return yield* new PenPhoneError({
        code: "unavailable",
        message: "Server Noise key is invalid.",
      });
    }
    const secret = NodeCrypto.randomBytes(32);
    const inviteId = serviceInviteId(secret);
    const psk = servicePsk(secret, live.nodeId, serverNoisePubBytes, PEN_SERVICE_NAME);
    const nowMs = yield* Clock.currentTimeMillis;
    const expiresAtMs = nowMs + Duration.toMillis(PAIR_INVITE_TTL);
    const expiresAtSeconds = Math.floor(expiresAtMs / 1000);
    const qrRelays = live.relays.slice(0, 2);
    const qrBytes = yield* Effect.try({
      try: () =>
        encodePairQr({
          nodeId: live.nodeId,
          serverNoisePub: serverNoisePubBytes,
          secret,
          expiresAt: expiresAtSeconds,
          relays: qrRelays,
        }),
      catch: (error) =>
        new PenPhoneError({
          code: "unavailable",
          message: `Could not encode pairing QR: ${error instanceof Error ? error.message : String(error)}`,
        }),
    });
    const pairUrl = `goat://pair?pen=${Buffer.from(qrBytes).toString("base64url")}`;
    yield* live.registration
      .setInvite({
        id: inviteId,
        psk: encodeKey32(psk),
        expiresAt: expiresAtMs,
      })
      .pipe(
        Effect.mapError(
          (error) =>
            new PenPhoneError({
              code: "unavailable",
              message: `Pen refused pairing invite: ${error.reason}`,
            }),
        ),
      );
    const settled = yield* Deferred.make<PairSettledOutcome>();
    const previous = yield* Ref.getAndSet(inviteRef, {
      id: inviteId,
      expiresAtMs,
      settled,
    });
    yield* settleInvite(previous, { status: 409, reason: "Pairing invite was replaced." });
    return {
      inviteId,
      expiresAt: new Date(expiresAtMs).toISOString(),
      expiresAtSeconds,
      nodeId: live.nodeId,
      serverNoisePub: live.serverNoisePub,
      relays: qrRelays,
      pairUrl,
    };
  });

  const submitPair: PenPhoneRuntime["Service"]["submitPair"] = Effect.fn(
    "PenPhoneRuntime.submitPair",
  )(function* (connection, input) {
    if (!connection.alive()) {
      return { status: 409 as const, reason: "Pairing connection closed." };
    }
    const live = yield* Ref.get(liveRef);
    if (
      live === undefined ||
      live.generation !== connection.generation ||
      connection.pairing.meshId !== live.meshId ||
      connection.pairing.self !== live.nodeId
    ) {
      return { status: 409 as const, reason: "Pairing connection is not current." };
    }
    const invite = yield* Ref.get(inviteRef);
    const nowMs = yield* Clock.currentTimeMillis;
    if (invite === undefined || invite.id !== connection.pairing.invite) {
      return { status: 409 as const, reason: "Pairing invite is no longer valid." };
    }
    if (nowMs > invite.expiresAtMs) {
      yield* settleInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    if (invite.outcome !== undefined) {
      return {
        status: 409 as const,
        reason:
          invite.outcome.status === 409
            ? invite.outcome.reason
            : "Pairing invite has already completed.",
      };
    }
    if (invite.submission !== undefined) {
      if (
        invite.submission.noisePub === connection.pairing.noisePub &&
        invite.submission.sas === connection.pairing.sas
      ) {
        return { status: 202 as const };
      }
      return { status: 409 as const, reason: "Pairing invite is already in use." };
    }
    const sasBytes = decodeKey32(connection.pairing.sas);
    if (sasBytes === null) {
      return { status: 409 as const, reason: "Invalid pairing SAS." };
    }
    invite.submission = {
      noisePub: connection.pairing.noisePub,
      sas: connection.pairing.sas,
      code: pairingCode(sasBytes),
      label: cleanLabel(input.label),
      ...(input.replacesDeviceId === undefined ? {} : { replacesDeviceId: input.replacesDeviceId }),
    };
    return { status: 202 as const };
  });

  const awaitPairResult: PenPhoneRuntime["Service"]["awaitPairResult"] = Effect.fn(
    "PenPhoneRuntime.awaitPairResult",
  )(function* (connection) {
    if (!connection.alive()) {
      return { status: 409 as const, reason: "Pairing connection closed." };
    }
    const live = yield* Ref.get(liveRef);
    if (
      live === undefined ||
      live.generation !== connection.generation ||
      connection.pairing.meshId !== live.meshId ||
      connection.pairing.self !== live.nodeId
    ) {
      return { status: 409 as const, reason: "Pairing connection is not current." };
    }
    const invite = yield* Ref.get(inviteRef);
    if (
      invite === undefined ||
      invite.id !== connection.pairing.invite ||
      invite.submission === undefined ||
      invite.submission.noisePub !== connection.pairing.noisePub ||
      invite.submission.sas !== connection.pairing.sas
    ) {
      return { status: 409 as const, reason: "No matching pairing request." };
    }
    if (invite.outcome !== undefined) return invite.outcome;
    const nowMs = yield* Clock.currentTimeMillis;
    const remainingMs = invite.expiresAtMs - nowMs;
    if (remainingMs <= 0) {
      yield* settleInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    const waitMs = Math.min(Duration.toMillis(PAIR_RESULT_HOLD), remainingMs);
    // @effect-diagnostics-next-line raceFirstWithSleepToTimeout:off -- the test observer must run after the hold timer arms.
    const outcome = yield* Effect.raceFirst(
      Effect.sleep(Duration.millis(waitMs)).pipe(Effect.as(Option.none<PairSettledOutcome>())),
      (options.onPairResultArmed ?? Effect.void).pipe(
        Effect.andThen(Deferred.await(invite.settled)),
        Effect.map(Option.some),
      ),
    );
    if (Option.isSome(outcome)) return outcome.value;
    const afterMs = yield* Clock.currentTimeMillis;
    if (afterMs >= invite.expiresAtMs) {
      yield* settleInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    return { status: 204 as const };
  });

  const approvePair: PenPhoneRuntime["Service"]["approvePair"] = Effect.fn(
    "PenPhoneRuntime.approvePair",
  )(function* (input) {
    const invite = yield* Ref.get(inviteRef);
    if (invite === undefined || invite.id !== input.inviteId) {
      return yield* new PenPhoneError({
        code: "not_found",
        message: "Pairing invite not found.",
      });
    }
    const nowMs = yield* Clock.currentTimeMillis;
    if (nowMs > invite.expiresAtMs) {
      yield* settleInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Pairing invite expired.",
      });
    }
    if (invite.outcome !== undefined) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Pairing invite has already been resolved.",
      });
    }
    const submission = invite.submission;
    if (submission === undefined) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "No phone has connected to this pairing invite yet.",
      });
    }
    const trimmedSas = input.sas.trim();
    const compactCode = trimmedSas.replace(/\s+/gu, "");
    if (!safeEqual(compactCode, submission.code) && !safeEqual(trimmedSas, submission.sas)) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Verification code does not match.",
      });
    }
    const enrolled = yield* enrollClient({
      noisePub: submission.noisePub,
      label: submission.label,
      ...(submission.replacesDeviceId === undefined
        ? {}
        : { replacesDeviceId: submission.replacesDeviceId }),
    });
    const live = yield* Ref.get(liveRef);
    if (live?.registration.cancelInvite !== undefined) {
      yield* live.registration.cancelInvite({ id: invite.id }).pipe(Effect.ignore);
    }
    const environment = yield* resolveEnvironmentInfo;
    const outcome: PairSettledOutcome = {
      status: 200,
      deviceId: enrolled.deviceId,
      environmentId: environment.environmentId,
      label: environment.label,
    };
    yield* settleInvite(invite, outcome);
    return {
      deviceId: enrolled.deviceId,
      environmentId: environment.environmentId,
      label: environment.label,
    };
  });

  const declinePair: PenPhoneRuntime["Service"]["declinePair"] = Effect.fn(
    "PenPhoneRuntime.declinePair",
  )(function* (input) {
    const invite = yield* Ref.get(inviteRef);
    if (invite === undefined || invite.id !== input.inviteId) {
      return yield* new PenPhoneError({
        code: "not_found",
        message: "Pairing invite not found.",
      });
    }
    yield* settleInvite(invite, { status: 409, reason: "Pairing was declined." });
    const live = yield* Ref.get(liveRef);
    if (live?.registration.cancelInvite !== undefined) {
      yield* live.registration.cancelInvite({ id: invite.id }).pipe(Effect.ignore);
    }
    yield* Ref.update(inviteRef, (current) =>
      current?.id === input.inviteId ? undefined : current,
    );
    return { declined: true as const };
  });

  return PenPhoneRuntime.of({
    endpoint: Ref.get(liveRef).pipe(
      Effect.map((live) =>
        live === undefined
          ? undefined
          : {
              nodeId: live.nodeId,
              serverNoisePub: live.serverNoisePub,
              relays: [...live.relays],
            },
      ),
    ),
    listenerPort: Ref.get(liveRef).pipe(Effect.map((live) => live?.port)),
    listClients: Ref.get(clientsRef),
    enrollClient,
    issueClientSession,
    mintPairInvite,
    submitPair,
    awaitPairResult,
    approvePair,
    declinePair,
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
