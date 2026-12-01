import { EnvironmentId, ServerConfig } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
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
import { registerGoat2GitMethods } from "./gitMethods.ts";
import { registerGoat2Methods } from "./shellMethod.ts";
import { subscribeGoat2ProviderStatuses } from "./providersConfig.ts";
import { registerGoat2SearchMethods } from "./searchMethods.ts";
import { registerGoat2TerminalMethods } from "./terminalMethods.ts";
import { registerGoat2UsageMethods } from "./usageMethods.ts";
import { registerGoat2WorkspaceMethods } from "./workspaceMethods.ts";
import { Goat2MachineIdentity } from "./machineIdentity.ts";
import { makeGoat2Wire, Goat2WireError } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
export const goat2Methods: Record<
  string,
  (wire: Wire, input: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>
> = Object.assign(
  Object.create(null),
  registerGoat2Methods(),
  registerGoat2UsageMethods(),
  registerGoat2WorkspaceMethods(),
  registerGoat2TerminalMethods(),
  registerGoat2GitMethods(),
  registerGoat2SearchMethods(),
);

export const makeGoat2RpcSession = (
  connection: PreparedConnection,
  socket: Socket.WebSocketLike,
  options: { newId?: () => string; recordIdentity?: boolean; silenceTimeoutMs?: number } = {},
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
    const mapError = (error: { reason?: string; message?: string }) =>
      error instanceof Goat2WireError && error.kind === "unsupported_version"
        ? new ConnectionBlockedError({
            reason: "unsupported",
            detail: error.message,
          })
        : new ConnectionTransientError({
            reason: "transport",
            detail: `${connection.label} disconnected: ${error.reason ?? error.message ?? "socket closed"}`,
          });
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
    const ready = getHello.pipe(Effect.asVoid);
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
    const initialConfig = getHello.pipe(
      Effect.map((h) =>
        Schema.decodeUnknownSync(ServerConfig)({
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
          providers: [],
          availableEditors: [],
          observability: {
            logsDirectoryPath: "/",
            localTracingEnabled: false,
            otlpTracesEnabled: false,
            otlpMetricsEnabled: false,
            otlpLogsEnabled: false,
          },
          settings: {},
        }),
      ),
    );
    const closed = wire.closed.pipe(Effect.mapError(mapError));
    const client = new Proxy(
      {},
      {
        get(_obj, key) {
          if (typeof key !== "string") return undefined;
          return (input: unknown) => {
            const handler = goat2Methods[key];
            if (handler) return handler(wire, input);
            // The unknown-tag cause makes durable subscriptions wait for a new session instead of retrying.
            const reason = new Socket.SocketReadError({ cause: new Error(`Unknown request tag: ${key}`) });
            Object.defineProperty(reason, "message", { value: `${key} is not on GOAT 2 yet` });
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
          initialConfig.pipe(
            Effect.map((config) =>
              Stream.concat(
                Stream.succeed({ version: 1 as const, type: "snapshot" as const, config }),
                Stream.merge(
                  subscribeGoat2ProviderStatuses(wire),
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
              ),
            ),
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
          Effect.suspend(() =>
            !wire.responsive || socket.readyState >= 2
              ? Effect.fail(
                  new ConnectionTransientError({
                    reason: "transport",
                    detail: `${connection.label} disconnected.`,
                  }),
                )
              : Effect.void,
          ),
        ),
      ),
      inboundFrames: Effect.sync(() => wire.inboundFrames),
      closed,
    };
    return session;
  });
