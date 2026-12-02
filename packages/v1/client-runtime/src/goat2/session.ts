import {
  EnvironmentId,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  ServerConfig,
  WS_METHODS,
  type ServerConfigStreamProviderStatusesEvent,
  type ServerProvider,
} from "@goat/contracts";
import type { MachineInterest, MachineRef } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as Socket from "effect/socket/Socket";
import * as RpcClientError from "effect/rpc/RpcClientError";
import { WsRpcGroup, type WsRpcProtocolClient } from "../rpc/protocol.ts";
import type { RpcSession } from "../rpc/session.ts";
import { environmentMismatchError } from "../connection/errors.ts";
import {
  ConnectionBlockedError,
  ConnectionTransientError,
  type PreparedConnection,
} from "../connection/model.ts";
import { registerGoat2BotMethods } from "./botMethods.ts";
import { registerGoat2GitMethods } from "./gitMethods.ts";
import { registerGoat2HandoffMethods } from "./handoffMethods.ts";
import { registerGoat2MediaMethods } from "./mediaMethods.ts";
import { registerGoat2PrMethods } from "./prMethods.ts";
import { registerGoat2ProjectMethods } from "./projectMethods.ts";
import { registerGoat2Methods } from "./shellMethod.ts";
import { subscribeGoat2ProviderUpdates } from "./providersConfig.ts";
import { registerGoat2SearchMethods } from "./searchMethods.ts";
import { registerGoat2TerminalMethods } from "./terminalMethods.ts";
import { registerGoat2UsageMethods } from "./usageMethods.ts";
import { registerGoat2WorkspaceMethods } from "./workspaceMethods.ts";
import { Goat2MachineIdentity } from "./machineIdentity.ts";
import { makeGoat2Wire, Goat2WireError } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const PEN_OVER_CAP_CLOSE_CODE = 4430;
const PEN_OVER_CAP_ERROR_CODE = "ERR_PEN_OVER_CAP";
const PEN_OVER_CAP_BACKOFF_MS = 60_000;

interface Goat2PenSocketLike extends Socket.WebSocketLike {
  readonly peekReconnectDelayMs?: () => number | null;
  readonly getReconnectDelayMs?: () => number;
  readonly failure?: unknown;
  readonly isOverCap?: boolean;
}

const isOverCapMessage = (value: unknown): boolean =>
  typeof value === "string" &&
  (value === PEN_OVER_CAP_ERROR_CODE ||
    value.startsWith(`${PEN_OVER_CAP_ERROR_CODE}:`) ||
    value.includes(PEN_OVER_CAP_ERROR_CODE));

const isOverCapSocketFailure = (
  socket: Goat2PenSocketLike,
  error: { readonly code?: number; readonly reason?: string; readonly message?: string },
): boolean => {
  if (socket.isOverCap === true) return true;
  if (error.code === PEN_OVER_CAP_CLOSE_CODE) return true;
  if (isOverCapMessage(error.reason) || isOverCapMessage(error.message)) return true;
  const failure = socket.failure;
  if (typeof failure === "object" && failure !== null) {
    const code = (failure as { readonly code?: unknown }).code;
    if (code === PEN_OVER_CAP_ERROR_CODE) return true;
    const message = (failure as { readonly message?: unknown }).message;
    if (isOverCapMessage(message)) return true;
  }
  return false;
};

const resolveRetryAfterMillis = (
  socket: Goat2PenSocketLike,
  error: { readonly code?: number; readonly reason?: string; readonly message?: string },
): number | undefined => {
  if (!isOverCapSocketFailure(socket, error)) {
    return undefined;
  }
  let retryAfterMillis = PEN_OVER_CAP_BACKOFF_MS;
  if (typeof socket.peekReconnectDelayMs === "function") {
    try {
      const delay = socket.peekReconnectDelayMs();
      if (typeof delay === "number" && Number.isFinite(delay) && delay > 0) {
        retryAfterMillis = Math.max(retryAfterMillis, delay);
      }
    } catch {
      // Fall back to the default OverCap backoff floor below.
    }
  } else if (typeof socket.getReconnectDelayMs === "function" && socket.readyState === 3) {
    try {
      const delay = socket.getReconnectDelayMs();
      if (typeof delay === "number" && Number.isFinite(delay) && delay > 0) {
        retryAfterMillis = Math.max(retryAfterMillis, delay);
      }
    } catch {
      // Fall back to the default OverCap backoff floor below.
    }
  }
  return retryAfterMillis;
};

export const GOAT2_OPEN_MACHINE_METHOD = "goat2.openMachine" as const;
export const GOAT2_SET_MACHINE_INTEREST_METHOD = "goat2.setMachineInterest" as const;
export const GOAT2_COMPUTER_USE_STATES_METHOD = "goat2.computerUseStates" as const;
export const GOAT2_STOP_COMPUTER_USE_METHOD = "goat2.stopComputerUse" as const;
export const GOAT2_RESUME_COMPUTER_USE_METHOD = "goat2.resumeComputerUse" as const;

export type Goat2MachineInterestLevel = "visible" | "focus" | "summary" | "none" | MachineInterest;

function normalizeGoat2MachineInterestLevel(level: Goat2MachineInterestLevel): MachineInterest {
  return level === "none" ? "summary" : level;
}

export interface OpenGoat2MachineInput {
  readonly machine: MachineRef;
  readonly clientRequestId?: string;
}

export interface SetGoat2MachineInterestInput {
  readonly machine: MachineRef;
  readonly level: Goat2MachineInterestLevel;
  readonly clientRequestId?: string;
}

export function openGoat2Machine(wire: Wire, input: OpenGoat2MachineInput) {
  return wire.command(
    { type: "open_machine", machine: input.machine },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export function setGoat2MachineInterest(wire: Wire, input: SetGoat2MachineInterestInput) {
  return wire.command(
    {
      type: "set_machine_interest",
      machine: input.machine,
      level: normalizeGoat2MachineInterestLevel(input.level),
    },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export interface StopGoat2ComputerUseInput {
  readonly reason?: string;
  readonly clientRequestId?: string;
}

export interface ResumeGoat2ComputerUseInput {
  readonly clientRequestId?: string;
}

export function stopGoat2ComputerUse(wire: Wire, input: StopGoat2ComputerUseInput = {}) {
  return wire.command(
    {
      type: "stop_computer_use",
      ...(input.reason !== undefined ? { reason: input.reason } : {}),
    },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export function resumeGoat2ComputerUse(wire: Wire, input: ResumeGoat2ComputerUseInput = {}) {
  return wire.command(
    { type: "resume_computer_use" },
    input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
  );
}

export const registerGoat2ComputerUseMethods = () => ({
  [GOAT2_COMPUTER_USE_STATES_METHOD]: (wire: Wire) => wire.computerUseStates,
  [GOAT2_STOP_COMPUTER_USE_METHOD]: (wire: Wire, input: unknown) =>
    stopGoat2ComputerUse(wire, (input ?? {}) as StopGoat2ComputerUseInput),
  [GOAT2_RESUME_COMPUTER_USE_METHOD]: (wire: Wire, input: unknown) =>
    resumeGoat2ComputerUse(wire, (input ?? {}) as ResumeGoat2ComputerUseInput),
  [WS_METHODS.computerUseStatusChanges]: (wire: Wire) =>
    Stream.suspend(() => {
      let revision = 0;
      return wire.computerUseStates.pipe(Stream.map(() => ({ revision: ++revision })));
    }),
  [WS_METHODS.computerUseStopAll]: (wire: Wire, input: unknown) =>
    stopGoat2ComputerUse(wire, (input ?? {}) as StopGoat2ComputerUseInput).pipe(
      Effect.map((value) => ({
        stopped: value?.computerUseState?.emergencyStopped === false ? 0 : 1,
      })),
    ),
  [WS_METHODS.computerUseResume]: (wire: Wire, input: unknown) =>
    resumeGoat2ComputerUse(wire, (input ?? {}) as ResumeGoat2ComputerUseInput).pipe(Effect.as({})),
});

export const registerGoat2MachineMethods = () => ({
  [GOAT2_OPEN_MACHINE_METHOD]: (wire: Wire, input: unknown) =>
    openGoat2Machine(wire, input as OpenGoat2MachineInput),
  [GOAT2_SET_MACHINE_INTEREST_METHOD]: (wire: Wire, input: unknown) =>
    setGoat2MachineInterest(wire, input as SetGoat2MachineInterestInput),
});

export const goat2Methods: Record<
  string,
  (wire: Wire, input: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>
> = Object.assign(
  Object.create(null),
  registerGoat2Methods(),
  registerGoat2MachineMethods(),
  registerGoat2ComputerUseMethods(),
  registerGoat2UsageMethods(),
  registerGoat2WorkspaceMethods(),
  registerGoat2TerminalMethods(),
  registerGoat2GitMethods(),
  registerGoat2SearchMethods(),
  registerGoat2BotMethods(),
  registerGoat2MediaMethods(),
  registerGoat2HandoffMethods(),
  registerGoat2PrMethods(),
  registerGoat2ProjectMethods(),
);

export const makeGoat2RpcSession = (
  connection: PreparedConnection,
  socket: Socket.WebSocketLike,
  options: {
    newId?: () => string;
    recordIdentity?: boolean;
    silenceTimeoutMs?: number;
    subscribeProvidersOnConnect?: boolean;
  } = {},
) =>
  Effect.gen(function* () {
    const identity = yield* Effect.serviceOption(Goat2MachineIdentity);
    const newId = options.newId ?? Option.getOrUndefined(identity)?.newId;
    const wire = yield* makeGoat2Wire(socket, { ...(newId ? { newId } : {}), ...(options.silenceTimeoutMs === undefined ? {} : { silenceTimeoutMs: options.silenceTimeoutMs }) });
    const target = connection.target;
    if (target._tag !== "Goat2PenConnectionTarget")
      return yield* new ConnectionBlockedError({
        reason: "configuration",
        detail: "Expected a Pen target.",
      });
    const penSocket = socket as Goat2PenSocketLike;
    const mapError = (error: { code?: number; reason?: string; message?: string }) => {
      if (error instanceof Goat2WireError && error.kind === "unsupported_version") {
        return new ConnectionBlockedError({
          reason: "unsupported",
          detail: error.message,
        });
      }
      const retryAfterMillis = resolveRetryAfterMillis(penSocket, error);
      return new ConnectionTransientError({
        reason: "transport",
        detail: `${connection.label} disconnected: ${error.reason ?? error.message ?? "socket closed"}`,
        ...(retryAfterMillis !== undefined ? { retryAfterMillis } : {}),
      });
    };
    const getHello = yield* wire.hello.pipe(
      Effect.mapError(mapError),
      Effect.flatMap((h) =>
        target.environmentId && target.environmentId !== h.environmentId
          ? Effect.fail(
              environmentMismatchError({
                expected: target.environmentId,
                actual: EnvironmentId.make(h.environmentId),
              }),
            )
          : Effect.succeed(h),
      ),
      Effect.cached,
    );
    const sessionScope = yield* Scope.Scope;
    const ready = getHello.pipe(Effect.asVoid);
    const liveProvidersRef = yield* Ref.make<{
      readonly revision: number;
      readonly providers: ReadonlyArray<ServerProvider>;
      readonly providerHandoff: boolean;
    }>({ revision: 0, providers: [], providerHandoff: false });
    const providerUpdates = yield* PubSub.sliding<{
      readonly revision: number;
      readonly event: ServerConfigStreamProviderStatusesEvent;
    }>(16);
    const providersStreamStarted = yield* Ref.make(false);
    const ensureProvidersSubscription = Effect.gen(function* () {
      if (yield* Ref.getAndSet(providersStreamStarted, true)) return;
      yield* getHello.pipe(
        Effect.andThen(
          subscribeGoat2ProviderUpdates(wire).pipe(
            Stream.runForEach(({ event, providerHandoff }) =>
              Ref.updateAndGet(liveProvidersRef, (current) => ({
                revision: current.revision + 1,
                providers: event.payload.providers,
                providerHandoff,
              })).pipe(
                Effect.flatMap((next) =>
                  PubSub.publish(providerUpdates, { revision: next.revision, event }),
                ),
              ),
            ),
          ),
        ),
        Effect.catch(() => Effect.void),
        Effect.forkIn(sessionScope),
      );
    });
    const shouldSubscribeProvidersOnConnect =
      options.subscribeProvidersOnConnect ?? options.recordIdentity !== false;
    if (shouldSubscribeProvidersOnConnect) {
      yield* ensureProvidersSubscription;
    }
    if (options.recordIdentity !== false && Option.isSome(identity)) {
      const service = identity.value;
      const write = (operation: () => Promise<void>) =>
        Effect.gen(function* () {
          for (let attempt = 0; attempt < 5; attempt++) {
            const result = yield* Effect.tryPromise({ try: operation, catch: (e) => e }).pipe(
              Effect.result,
            );
            if (result._tag === "Success") return;
            if (!service.isBusyError(result.failure) || attempt === 4) {
              yield* Effect.logWarning("Could not save GOAT 2 machine identity", result.failure);
              return;
            }
            yield* Effect.sleep(`${2 ** attempt} seconds`);
          }
        });
      yield* getHello.pipe(
        Effect.flatMap((h) =>
          Effect.gen(function* () {
            if (!target.environmentId)
              yield* write(() =>
                service.completeMachineIdentity(target.nodeId, {
                  environmentId: h.environmentId,
                  label: h.label,
                }),
              );
            yield* write(() =>
              service.noteMachineSession(target.nodeId, target.phoneKeyRef, h.phoneId),
            );
          }),
        ),
        Effect.catch(() => Effect.void),
        Effect.forkScoped,
      );
    }
    // Paths, platform, auth and settings are stand-ins until GOAT 2 exposes configuration.
    const initialConfigWithRevision = Effect.gen(function* () {
      const h = yield* getHello;
      const hostCapabilities = new Set(h.hello.capabilities);
      const attachmentsSupported =
        hostCapabilities.has("attachments") || hostCapabilities.has("http_tunnel");
      const { revision, providers } = yield* Ref.get(liveProvidersRef);
      const config = Schema.decodeUnknownSync(ServerConfig)({
        environment: {
          environmentId: h.environmentId,
          label: h.label,
          platform: { os: "linux", arch: "x64" },
          serverVersion: h.hello.hostVersion,
          capabilities: {
            serverResolvedCommandContext: true,
            threadStop: true,
            threadForkWorkspace: true,
            vcsBranchStatus: true,
            ...(attachmentsSupported
              ? {
                  attachmentUploads: true,
                  fileAttachments: { maxUploadBytes: PROVIDER_SEND_TURN_MAX_FILE_BYTES },
                  goatBotAttachments: true,
                }
              : {}),
            pullRequests: true,
            pullRequestChecks: true,
            threadPullRequests: true,
            threadSettlement: true,
            threadAutoSettlement: true,
            threadAutoSettleOptOut: true,
            threadSnooze: true,
            threadPinning: true,
            threadPinReorder: true,
            threadTitleRegeneration: true,
            threadVisitedTracking: true,
            projectOrganization: true,
            commandOutputStreaming: true,
            channelLedger: true,
            goatBotStatus: true,
            goatBotTaskChanges: true,
            goatBotProfiles: true,
            goatBotProfileEdit: true,
            goatBotMemberModelEdit: true,
            goatBotMembers: true,
            goatBotNotes: true,
            goatBotInstructions: true,
            goatBotProfileColor: true,
          },
        },
        auth: {
          policy: "loopback-browser",
          bootstrapMethods: ["one-time-token"],
          sessionMethods: ["browser-session-cookie", "bearer-access-token"],
          sessionCookieName: "goat-session",
        },
        cwd: "/",
        keybindingsConfigPath: "/",
        keybindings: [],
        issues: [],
        providers: [...providers],
        availableEditors: [],
        observability: {
          logsDirectoryPath: "/",
          localTracingEnabled: false,
          otlpTracesEnabled: false,
          otlpMetricsEnabled: false,
          otlpLogsEnabled: false,
        },
        settings: {},
        threadSnapshotPagination: true,
        threadResumeCompletionMarker: true,
      });
      return { revision, config };
    });
    const initialConfig = initialConfigWithRevision.pipe(Effect.map(({ config }) => config));
    const closed = wire.closed.pipe(Effect.mapError(mapError));
    const client = new Proxy(
      {},
      {
        get(_obj, key) {
          if (typeof key !== "string") return undefined;
          return (input: unknown) => {
            if (key === WS_METHODS.serverGetConfig) return initialConfig;
            const handler = goat2Methods[key];
            if (handler) return handler(wire, input);
            // The unknown-tag cause makes durable subscriptions wait for a new session instead of retrying.
            const reason = new Socket.SocketReadError({ cause: new Error(`Unknown request tag: ${key}`) });
            Object.defineProperty(reason, "message", {
              value: `Method "${key}" is not supported by this host`,
            });
            const error = new RpcClientError.RpcClientError({
              reason,
            });
            const rpc = WsRpcGroup.requests.get(key as never);
            return rpc && RpcSchema.isStreamSchema(rpc.successSchema)
              ? Stream.fail(error)
              : Effect.fail(error);
          };
        },
      },
    ) as WsRpcProtocolClient;
    const session: RpcSession = {
      client,
      ready,
      initialConfig,
      subscribeServerConfig: () =>
        Stream.unwrap(
          Effect.gen(function* () {
            const subscription = yield* PubSub.subscribe(providerUpdates);
            yield* ensureProvidersSubscription;
            const { revision, config } = yield* initialConfigWithRevision;
            return Stream.concat(
              Stream.succeed({ version: 1 as const, type: "snapshot" as const, config }),
              Stream.merge(
                Stream.fromSubscription(subscription).pipe(
                  Stream.filter((entry) => entry.revision > revision),
                  Stream.map((entry) => entry.event),
                ),
                Stream.fromEffect(closed).pipe(
                  Stream.mapError(
                    (error) =>
                      new RpcClientError.RpcClientError({
                        reason: new RpcClientError.RpcClientDefect({
                          message: error.message,
                          cause: error,
                        }),
                      }),
                  ),
                  Stream.drain,
                ),
                { haltStrategy: "right" },
              ),
            );
          }).pipe(
            Effect.mapError(
              (error) =>
                new RpcClientError.RpcClientError({
                  reason: new RpcClientError.RpcClientDefect({
                    message: error.message,
                    cause: error,
                  }),
                }),
            ),
          ),
        ),
      // M-A P3 item 5: replace this with a cheap host probe when available.
      probe: ready.pipe(
        Effect.andThen(
          Effect.suspend(() => {
            if (!wire.responsive || socket.readyState >= 2) {
              const retryAfterMillis =
                socket.readyState >= 2 ? resolveRetryAfterMillis(penSocket, {}) : undefined;
              return Effect.fail(
                new ConnectionTransientError({
                  reason: "transport",
                  detail: `${connection.label} disconnected.`,
                  ...(retryAfterMillis !== undefined ? { retryAfterMillis } : {}),
                }),
              );
            }
            return Effect.void;
          }),
        ),
      ),
      inboundFrames: Effect.sync(() => wire.inboundFrames),
      awaitingReply: Effect.sync(() => wire.awaitingReply),
      closed,
    };
    return session;
  });
