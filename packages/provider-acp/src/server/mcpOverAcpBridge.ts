import * as Deferred from "effect/Deferred";
// @effect-diagnostics preferSchemaOverJson:off
import * as Effect from "effect/Effect";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";
import type * as AcpSchema from "effect-acp/compat";

import { responsePayloads } from "@goat/shared/mcpResponsePayloads";

const MAX_CONNECTIONS = 16;
const MAX_MESSAGE_BYTES = 8 * 1024 * 1024;
/** How long a request may wait behind initialize, and initialize may take, before both fail. */
const HANDSHAKE_TIMEOUT_MS = 30_000;

interface JsonRpcEnvelope {
  readonly id?: unknown;
  readonly method?: unknown;
  readonly error?: unknown;
  readonly result?: unknown;
}

interface Connection {
  readonly mutex: Semaphore.Semaphore;
  sessionId: string | null;
  protocolVersion: string | null;
  nextRequestId: number;
  closing: boolean;
}

export class AcpMcpOverAcpError extends Error {
  readonly _tag = "AcpMcpOverAcpError";
  override readonly name = "AcpMcpOverAcpError";
}

const bridgeError = (cause: unknown): AcpMcpOverAcpError =>
  cause instanceof AcpMcpOverAcpError
    ? cause
    : new AcpMcpOverAcpError(cause instanceof Error ? cause.message : String(cause), { cause });

const asEnvelope = (value: unknown): JsonRpcEnvelope | null =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as JsonRpcEnvelope)
    : null;

function protocolVersionOf(payload: unknown): string | null {
  const result = asEnvelope(payload)?.result;
  if (typeof result !== "object" || result === null || Array.isArray(result)) return null;
  const protocolVersion = (result as { readonly protocolVersion?: unknown }).protocolVersion;
  return typeof protocolVersion === "string" && protocolVersion.length > 0 ? protocolVersion : null;
}

function errorMessage(error: unknown): string {
  if (typeof error !== "object" || error === null || Array.isArray(error)) {
    return "The MCP server returned an error.";
  }
  const message = (error as { readonly message?: unknown }).message;
  return typeof message === "string" && message.length > 0
    ? message
    : "The MCP server returned an error.";
}

export interface AcpMcpOverAcpBridgeOptions {
  readonly endpoint: string;
  readonly authorization: string;
  readonly allocateConnectionId: Effect.Effect<string>;
  readonly fetchImplementation?: (url: string, init?: RequestInit) => Promise<Response>;
}

export interface AcpMcpOverAcpBridge {
  readonly connect: (
    request: AcpSchema.ConnectMcpRequest,
  ) => Effect.Effect<AcpSchema.ConnectMcpResponse, AcpMcpOverAcpError>;
  readonly message: (
    request: AcpSchema.MessageMcpRequest,
  ) => Effect.Effect<AcpSchema.MessageMcpResponse, AcpMcpOverAcpError>;
  readonly notification: (
    request: AcpSchema.MessageMcpNotification,
  ) => Effect.Effect<void, AcpMcpOverAcpError>;
  readonly disconnect: (
    request: AcpSchema.DisconnectMcpRequest,
  ) => Effect.Effect<AcpSchema.DisconnectMcpResponse, AcpMcpOverAcpError>;
  readonly stopCalls: Effect.Effect<void>;
  readonly dispose: Effect.Effect<void>;
}

export const makeAcpMcpOverAcpBridge = Effect.fn("AcpMcpOverAcpBridge.make")(function* (
  options: AcpMcpOverAcpBridgeOptions,
): Effect.fn.Return<AcpMcpOverAcpBridge> {
  const fetchImplementation = options.fetchImplementation ?? fetch;
  const connections = yield* Effect.sync(() => new Map<string, Connection>());
  let callsStopped = yield* Deferred.make<void>();

  const connectionFor = (connectionId: string, markClosing = false) =>
    Effect.suspend(() => {
      const connection = connections.get(connectionId);
      if (connection === undefined || connection.closing) {
        return Effect.fail(
          new AcpMcpOverAcpError(`Unknown MCP-over-ACP connection "${connectionId}".`),
        );
      }
      if (markClosing) connection.closing = true;
      return Effect.succeed(connection);
    });

  // Only initialization needs ordering; negotiated calls may wait independently.
  const untilNegotiated = <A, E>(connection: Connection, effect: Effect.Effect<A, E>) =>
    Effect.suspend(() =>
      connection.protocolVersion === null
        ? connection.mutex
            .withPermits(1)(effect)
            .pipe(
              Effect.timeoutOrElse({
                duration: HANDSHAKE_TIMEOUT_MS,
                orElse: () =>
                  Effect.fail(
                    new AcpMcpOverAcpError(
                      `GOAT MCP session handshake did not finish within ${HANDSHAKE_TIMEOUT_MS / 1000}s.`,
                    ),
                  ),
              }),
            )
        : effect,
    );

  const sendNow = (
    connection: Connection,
    message: unknown,
  ): Effect.Effect<ReadonlyArray<unknown>, AcpMcpOverAcpError> =>
    untilNegotiated(
      connection,
      Effect.gen(function* () {
        const body = JSON.stringify(message);
        if (Buffer.byteLength(body) > MAX_MESSAGE_BYTES) {
          return yield* Effect.fail(new AcpMcpOverAcpError("MCP-over-ACP message exceeds 8 MiB."));
        }
        const response = yield* Effect.tryPromise({
          try: (signal) =>
            fetchImplementation(options.endpoint, {
              method: "POST",
              signal,
              headers: {
                "content-type": "application/json",
                accept: "application/json, text/event-stream",
                authorization: options.authorization,
                ...(connection.sessionId === null
                  ? {}
                  : { "mcp-session-id": connection.sessionId }),
                ...(connection.protocolVersion === null
                  ? {}
                  : { "mcp-protocol-version": connection.protocolVersion }),
              },
              body,
            }),
          catch: bridgeError,
        });
        connection.sessionId = response.headers.get("mcp-session-id") ?? connection.sessionId;
        if (!response.ok) {
          yield* Effect.promise(
            () => response.body?.cancel().catch(() => undefined) ?? Promise.resolve(),
          );
          return yield* Effect.fail(
            new AcpMcpOverAcpError(`GOAT MCP endpoint responded with HTTP ${response.status}.`),
          );
        }
        const payloads = [...(yield* Stream.runCollect(responsePayloads(response, bridgeError)))];
        for (const payload of payloads) {
          connection.protocolVersion = protocolVersionOf(payload) ?? connection.protocolVersion;
        }
        return payloads;
      }).pipe(Effect.mapError(bridgeError)),
    );

  const send = (connection: Connection, message: unknown) =>
    Effect.suspend(() =>
      Effect.raceFirst(
        sendNow(connection, message),
        Deferred.await(callsStopped).pipe(
          Effect.andThen(Effect.fail(new AcpMcpOverAcpError("The MCP call was stopped."))),
        ),
      ),
    );

  const disconnect = Effect.fn("mcpOverAcpBridge.disconnect")(function* (
    request: AcpSchema.DisconnectMcpRequest,
  ): Effect.fn.Return<AcpSchema.DisconnectMcpResponse, AcpMcpOverAcpError> {
    return yield* Effect.acquireUseRelease(
      connectionFor(request.connectionId, true),
      (connection) =>
        // An in-flight initialize may still issue the session ID, so close after negotiation.
        untilNegotiated(connection, disconnectRemote(connection)).pipe(
          Effect.timeoutOrElse({
            duration: "5 seconds",
            orElse: () =>
              Effect.fail(new AcpMcpOverAcpError("GOAT MCP endpoint did not answer disconnect.")),
          }),
        ),
      // The slot is freed even when the remote close fails: the agent may never retry, and
      // sixteen failed closes would otherwise refuse every later connection.
      (connection) =>
        Effect.sync(() => {
          if (connections.get(request.connectionId) === connection) {
            connections.delete(request.connectionId);
          }
        }),
    );
  });

  const disconnectRemote = Effect.fn("mcpOverAcpBridge.disconnectRemote")(function* (
    connection: Connection,
  ) {
    const sessionId = connection.sessionId;
    if (sessionId !== null) {
      const response = yield* Effect.tryPromise({
        try: (signal) =>
          fetchImplementation(options.endpoint, {
            method: "DELETE",
            signal,
            headers: {
              authorization: options.authorization,
              "mcp-session-id": sessionId,
              ...(connection.protocolVersion === null
                ? {}
                : { "mcp-protocol-version": connection.protocolVersion }),
            },
          }),
        catch: bridgeError,
      });
      yield* Effect.promise(
        () => response.body?.cancel().catch(() => undefined) ?? Promise.resolve(),
      );
      if (!response.ok && response.status !== 404) {
        return yield* Effect.fail(
          new AcpMcpOverAcpError(
            `GOAT MCP endpoint rejected disconnect with HTTP ${response.status}.`,
          ),
        );
      }
    }
    return {};
  });

  return {
    connect: Effect.fn("mcpOverAcpBridge.connect")(function* (request) {
      if (request.serverId !== "goat") {
        return yield* Effect.fail(
          new AcpMcpOverAcpError(`Unknown ACP MCP server "${request.serverId}".`),
        );
      }
      if (connections.size >= MAX_CONNECTIONS) {
        return yield* Effect.fail(new AcpMcpOverAcpError("Too many MCP-over-ACP connections."));
      }
      const connectionId = yield* options.allocateConnectionId;
      connections.set(connectionId, {
        mutex: yield* Semaphore.make(1),
        sessionId: null,
        protocolVersion: null,
        nextRequestId: 0,
        closing: false,
      });
      return { connectionId };
    }),
    message: Effect.fn("mcpOverAcpBridge.message")(function* (request) {
      const connection = yield* connectionFor(request.connectionId);
      const id = ++connection.nextRequestId;
      const payloads = yield* send(connection, {
        jsonrpc: "2.0",
        id,
        method: request.method,
        ...(request.params == null ? {} : { params: request.params }),
      });
      const response = payloads.find((payload) => asEnvelope(payload)?.id === id);
      const envelope = asEnvelope(response);
      if (envelope === null) {
        return yield* Effect.fail(
          new AcpMcpOverAcpError("MCP server did not return a matching response."),
        );
      }
      if (envelope.error !== undefined) {
        return yield* Effect.fail(new AcpMcpOverAcpError(errorMessage(envelope.error)));
      }
      return (envelope.result ?? null) as AcpSchema.MessageMcpResponse;
    }),
    notification: Effect.fn("mcpOverAcpBridge.notification")(function* (request) {
      const connection = yield* connectionFor(request.connectionId);
      yield* send(connection, {
        jsonrpc: "2.0",
        method: request.method,
        ...(request.params == null ? {} : { params: request.params }),
      });
    }),
    disconnect,
    stopCalls: Effect.suspend(() => {
      const stopped = callsStopped;
      callsStopped = Deferred.makeUnsafe();
      return Deferred.succeed(stopped, undefined);
    }).pipe(Effect.asVoid),
    dispose: Effect.suspend(() =>
      Effect.forEach(
        [...connections.keys()],
        (connectionId) => disconnect({ connectionId }).pipe(Effect.ignore),
        { concurrency: "unbounded", discard: true },
      ).pipe(Effect.ensuring(Effect.sync(() => connections.clear()))),
    ),
  };
});
