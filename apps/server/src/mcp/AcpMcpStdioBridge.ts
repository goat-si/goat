// Relay JSON-RPC verbatim; schema decoding would reject foreign payloads.
// @effect-diagnostics nodeBuiltinImport:off preferSchemaOverJson:off
import { readAcpMcpLines } from "./AcpMcpLineReader.ts";

import { ignoreClosedPipe } from "@goat/shared/closedPipe";
import { discardResponseBody, responsePayloads } from "@goat/shared/mcpResponsePayloads";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Result from "effect/Result";
import * as Fiber from "effect/Fiber";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";

/** ACP mandates stdio MCP support; HTTP/SSE support varies. */

/**
 * transport: the endpoint could not be reached or the connection dropped.
 * http: it answered with a non-2xx status. protocol: it answered with
 * something that is not a usable MCP response. rpc: it returned a JSON-RPC
 * error, such as an unknown tool.
 */
export type AcpMcpBridgeErrorKind = "transport" | "http" | "protocol" | "rpc";

export class AcpMcpBridgeError extends Error {
  readonly _tag = "AcpMcpBridgeError";
  readonly kind: AcpMcpBridgeErrorKind;
  readonly stage?: "initialize" | undefined;
  readonly status: number | undefined;
  /** The JSON-RPC error code, for an rpc error that has one. */
  readonly rpcCode: number | undefined;
  /** The JSON-RPC error's own message, without its data. */
  readonly rpcMessage: string | undefined;
  /** True when the JSON-RPC error's data says the call may have started. */
  readonly rpcMayHaveStarted: boolean;
  constructor(
    message: string,
    options?: {
      readonly cause?: unknown;
      readonly kind?: AcpMcpBridgeErrorKind;
      readonly stage?: "initialize" | undefined;
      readonly status?: number;
      readonly rpcCode?: number;
      readonly rpcMessage?: string;
      readonly rpcMayHaveStarted?: boolean;
    },
  ) {
    super(message, options?.cause === undefined ? undefined : { cause: options.cause });
    this.kind = options?.kind ?? "transport";
    this.stage = options?.stage;
    this.status = options?.status;
    this.rpcCode = options?.rpcCode;
    this.rpcMessage = options?.rpcMessage;
    this.rpcMayHaveStarted = options?.rpcMayHaveStarted === true;
  }
}

const bridgeError = (cause: unknown): AcpMcpBridgeError =>
  cause instanceof AcpMcpBridgeError
    ? cause
    : new AcpMcpBridgeError(cause instanceof Error ? cause.message : String(cause), { cause });

interface JsonRpcEnvelope {
  readonly id?: unknown;
  readonly method?: unknown;
  readonly error?: unknown;
  readonly result?: unknown;
}

const MCP_PROTOCOL_VERSION = "2025-06-18";

/** Ending a session is best effort; a server that does not answer must not hold the caller. */
const SESSION_END_TIMEOUT_MS = 2_000;

export interface AcpMcpStdioBridgeOptions {
  readonly endpoint: string;
  readonly authorization: string;
  readonly input: NodeJS.ReadableStream;
  readonly output: { write(chunk: string): unknown };
  readonly fetchImplementation?: (url: string, init?: RequestInit) => Promise<Response>;
  /** How long initialize may take before it, and the requests queued behind it, fail. */
  readonly handshakeTimeoutMs?: number;
  /** Deadline for one forwarded request other than tools/call. */
  readonly requestTimeoutMs?: number;
  /** Deadline for one tools/call; GOAT tools may block for minutes by design. */
  readonly toolCallTimeoutMs?: number;
  /** Requests in flight at once; a request past it is refused at once. */
  readonly maxConcurrentRequests?: number;
}

function asEnvelope(value: unknown): JsonRpcEnvelope | null {
  return typeof value === "object" && value !== null ? (value as JsonRpcEnvelope) : null;
}

function protocolVersionOf(entry: unknown): string | null {
  const result = asEnvelope(entry)?.result;
  const version =
    typeof result === "object" && result !== null
      ? (result as { readonly protocolVersion?: unknown }).protocolVersion
      : undefined;
  return typeof version === "string" && version.length > 0 ? version : null;
}

function replyToServerRequest(envelope: JsonRpcEnvelope): unknown {
  return envelope.method === "ping"
    ? { jsonrpc: "2.0", id: envelope.id, result: {} }
    : { jsonrpc: "2.0", id: envelope.id, error: { code: -32601, message: "Method not found" } };
}

export interface AcpMcpToolCallOptions<E = never, R = never> {
  readonly endpoint: string;
  readonly authorization: string;
  readonly tool: string;
  readonly arguments: Readonly<Record<string, unknown>>;
  readonly fetchImplementation?: (url: string, init?: RequestInit) => Promise<Response>;
  /**
   * Runs after the session handshake, right before the tool request is sent.
   * A failure here sends nothing. Callers use it to re-check authority that
   * may have changed while the handshake ran.
   */
  readonly beforeToolCall?: Effect.Effect<void, E, R>;
}

type FetchImplementation = (url: string, init?: RequestInit) => Promise<Response>;

/** Sends DELETE for an HTTP MCP session, giving up after SESSION_END_TIMEOUT_MS. */
const endMcpSession = (
  fetchImplementation: FetchImplementation,
  endpoint: string,
  headers: Record<string, string>,
): Effect.Effect<void> =>
  Effect.tryPromise((signal) =>
    fetchImplementation(endpoint, { method: "DELETE", signal, headers }),
  ).pipe(
    Effect.flatMap(discardResponseBody),
    // Finalizers run uninterruptibly; the deadline must still abort a hung request.
    Effect.interruptible,
    Effect.timeout(SESSION_END_TIMEOUT_MS),
    Effect.ignore,
  );

/** A sender bound to one HTTP MCP session, and the request that ends that session. */
function makeAcpMcpSender(options: {
  readonly endpoint: string;
  readonly authorization: string;
  readonly fetchImplementation?: FetchImplementation | undefined;
}) {
  const fetchImplementation = options.fetchImplementation ?? fetch;
  let sessionId: string | null = null;
  let protocolVersion: string | null = null;
  const headers = () => ({
    accept: "application/json, text/event-stream",
    authorization: options.authorization,
    ...(sessionId === null ? {} : { "mcp-session-id": sessionId }),
    ...(protocolVersion === null ? {} : { "mcp-protocol-version": protocolVersion }),
  });

  const send = Effect.fn("AcpMcpStdioBridge.send")(function* (
    message: unknown,
  ): Effect.fn.Return<ReadonlyArray<unknown>, AcpMcpBridgeError> {
    const response = yield* Effect.tryPromise({
      // Interrupting the request (a caller's timeout) aborts the HTTP call.
      try: (signal) =>
        fetchImplementation(options.endpoint, {
          method: "POST",
          signal,
          headers: { "content-type": "application/json", ...headers() },
          body: JSON.stringify(message),
        }),
      catch: bridgeError,
    });
    sessionId = response.headers.get("mcp-session-id") ?? sessionId;
    if (!response.ok) {
      yield* discardResponseBody(response);
      return yield* Effect.fail(
        new AcpMcpBridgeError(`GOAT MCP endpoint responded with HTTP ${response.status}.`, {
          kind: "http",
          status: response.status,
        }),
      );
    }
    const payloads: Array<unknown> = [];
    yield* Stream.runForEach(responsePayloads(response, bridgeError), (payload) => {
      protocolVersion = protocolVersionOf(payload) ?? protocolVersion;
      const envelope = asEnvelope(payload);
      if (envelope?.id !== undefined && typeof envelope.method === "string") {
        return send(replyToServerRequest(envelope)).pipe(Effect.asVoid);
      }
      payloads.push(payload);
      return Effect.void;
    });
    return payloads;
  });

  const terminate = Effect.suspend(() =>
    sessionId === null
      ? Effect.void
      : endMcpSession(fetchImplementation, options.endpoint, headers()),
  );

  return { send, terminate };
}

const initializeAcpMcpSession = Effect.fn("AcpMcpStdioBridge.initialize")(function* (
  send: ReturnType<typeof makeAcpMcpSender>["send"],
  clientName: string,
) {
  const initializeId = "t3-acp-cli-initialize";
  const initialized = yield* send({
    jsonrpc: "2.0",
    id: initializeId,
    method: "initialize",
    params: {
      protocolVersion: MCP_PROTOCOL_VERSION,
      capabilities: {},
      clientInfo: { name: clientName, version: "0.0.0" },
    },
  });
  const initializeResponse = initialized.find((entry) => asEnvelope(entry)?.id === initializeId);
  if (initializeResponse === undefined || asEnvelope(initializeResponse)?.error !== undefined) {
    return yield* Effect.fail(
      new AcpMcpBridgeError("GOAT MCP endpoint rejected initialization.", {
        kind: "protocol",
        stage: "initialize",
      }),
    );
  }
  yield* send({ jsonrpc: "2.0", method: "notifications/initialized" });
});

/** Opens an authenticated HTTP MCP session, ended with DELETE when the scope closes. */
const openAcpMcpSession = Effect.fn("AcpMcpStdioBridge.openSession")(function* (
  options: {
    readonly endpoint: string;
    readonly authorization: string;
    readonly fetchImplementation?: FetchImplementation | undefined;
  },
  clientName: string,
) {
  const { send, terminate } = makeAcpMcpSender(options);
  // Registered before the handshake so a session the server opened is ended
  // even when the handshake fails.
  yield* Effect.addFinalizer(() => terminate);
  yield* initializeAcpMcpSession(send, clientName);
  return send;
});

export interface McpToolSessionOptions {
  readonly endpoint: string;
  readonly authorization: string;
  readonly clientName: string;
  readonly fetchImplementation?: FetchImplementation;
}

export interface McpToolSession {
  /** Resolves to the JSON-RPC `result` of `tools/call`, a `CallToolResult`. */
  readonly call: (
    tool: string,
    args: Readonly<Record<string, unknown>>,
  ) => Effect.Effect<unknown, AcpMcpBridgeError>;
}

/** One initialized MCP session over GOAT's HTTP endpoint, ended when the scope closes. */
export const mcpToolSession = Effect.fn("AcpMcpStdioBridge.mcpToolSession")(function* (
  options: McpToolSessionOptions,
) {
  const send = yield* openAcpMcpSession(options, options.clientName);
  let nextId = 0;
  return {
    call: (tool, args) =>
      Effect.gen(function* () {
        const id = `goat-cli-${nextId++}`;
        const responses = yield* send({
          jsonrpc: "2.0",
          id,
          method: "tools/call",
          params: { name: tool, arguments: args },
        });
        return yield* requestResult(responses, id, "GOAT MCP tool call");
      }),
  } satisfies McpToolSession;
});

/** The single response to a request sent on an MCP session, or a protocol error. */
function requestResult(
  responses: ReadonlyArray<unknown>,
  id: string,
  describe: string,
): Effect.Effect<unknown, AcpMcpBridgeError> {
  const envelope = asEnvelope(responses.find((entry) => asEnvelope(entry)?.id === id));
  if (envelope === null || envelope.error !== undefined) {
    const { code, message, data } =
      (envelope?.error as
        | { readonly code?: unknown; readonly message?: unknown; readonly data?: unknown }
        | undefined) ?? {};
    const mayHaveStarted =
      typeof data === "object" &&
      data !== null &&
      (data as { readonly mayHaveStarted?: unknown }).mayHaveStarted === true;
    return Effect.fail(
      new AcpMcpBridgeError(
        `${describe} failed${envelope?.error === undefined ? "." : `: ${JSON.stringify(envelope.error)}`}`,
        {
          kind: envelope === null ? "protocol" : "rpc",
          ...(typeof code === "number" ? { rpcCode: code } : {}),
          ...(typeof message === "string" ? { rpcMessage: message } : {}),
          ...(mayHaveStarted ? { rpcMayHaveStarted: true } : {}),
        },
      ),
    );
  }
  return Effect.succeed(envelope.result);
}

/**
 * Call one MCP tool through a fresh authenticated HTTP session.
 *
 * This is the terminal fallback for ACP agents that accept `mcpServers` in
 * `session/new` but fail to expose those tools to their model. Compliant ACP
 * agents continue to use the stdio bridge above.
 */
export function callAcpMcpTool<E = never, R = never>(
  options: AcpMcpToolCallOptions<E, R>,
): Effect.Effect<unknown, AcpMcpBridgeError | E, R> {
  return Effect.gen(function* () {
    const send = yield* openAcpMcpSession(options, "t3-code-acp-cli");
    if (options.beforeToolCall !== undefined) yield* options.beforeToolCall;

    const callId = "t3-acp-cli-tool-call";
    const responses = yield* send({
      jsonrpc: "2.0",
      id: callId,
      method: "tools/call",
      params: { name: options.tool, arguments: options.arguments },
    });
    return yield* requestResult(responses, callId, "GOAT MCP tool call");
  }).pipe(Effect.scoped);
}

/** A tool as `tools/list` describes it: its name and the arguments it declares. */
export interface AcpMcpListedTool {
  readonly name: string;
  readonly argumentNames: ReadonlyArray<string>;
  /**
   * The fields each object argument declares, by argument name. A server that decodes an
   * object drops fields it does not know, so only this shows a nested field will be kept.
   */
  readonly nestedArgumentNames?: Readonly<Record<string, ReadonlyArray<string>>>;
}

/** Property names of an object schema, or of the object branch of a nullable/optional union. */
const objectPropertyNames = (schema: unknown): ReadonlyArray<string> | undefined => {
  if (typeof schema !== "object" || schema === null) return undefined;
  const entry = schema as { readonly properties?: unknown; readonly anyOf?: unknown };
  if (typeof entry.properties === "object" && entry.properties !== null)
    return Object.keys(entry.properties);
  if (!Array.isArray(entry.anyOf)) return undefined;
  for (const branch of entry.anyOf) {
    const names = objectPropertyNames(branch);
    if (names !== undefined) return names;
  }
  return undefined;
};

/**
 * List the tools an MCP endpoint offers, with the top-level arguments each declares.
 * Callers use it to send an optional argument only to servers that understand it.
 */
export function listAcpMcpTools(options: {
  readonly endpoint: string;
  readonly authorization: string;
  /** Reject incomplete catalogs when the caller uses them for admission. */
  readonly strict?: boolean;
  readonly fetchImplementation?:
    | ((url: string, init?: RequestInit) => Promise<Response>)
    | undefined;
}): Effect.Effect<ReadonlyArray<AcpMcpListedTool>, AcpMcpBridgeError> {
  return Effect.gen(function* () {
    const send = yield* openAcpMcpSession(options, "t3-code-acp-cli");
    const listId = "t3-acp-cli-tools-list";
    const responses = yield* send({ jsonrpc: "2.0", id: listId, method: "tools/list" });
    const result = yield* requestResult(responses, listId, "GOAT MCP tool listing");
    const tools = (result as { readonly tools?: unknown } | null)?.tools;
    if (
      options.strict === true &&
      (!Array.isArray(tools) ||
        tools.some((tool) => {
          if (typeof tool !== "object" || tool === null || Array.isArray(tool)) return true;
          const entry = tool as { readonly name?: unknown; readonly inputSchema?: unknown };
          if (typeof entry.name !== "string" || entry.name.length === 0) return true;
          if (
            typeof entry.inputSchema !== "object" ||
            entry.inputSchema === null ||
            Array.isArray(entry.inputSchema)
          )
            return true;
          const schema = entry.inputSchema as {
            readonly type?: unknown;
            readonly properties?: unknown;
          };
          return (
            schema.type !== "object" ||
            (schema.properties !== undefined &&
              (typeof schema.properties !== "object" ||
                schema.properties === null ||
                Array.isArray(schema.properties)))
          );
        }))
    )
      return yield* Effect.fail(
        new AcpMcpBridgeError("GOAT MCP returned a malformed tool catalog.", {
          kind: "protocol",
        }),
      );
    if (!Array.isArray(tools)) return [];
    return tools.flatMap((tool): ReadonlyArray<AcpMcpListedTool> => {
      // A remote can return anything here; skip entries that are not objects.
      if (typeof tool !== "object" || tool === null) return [];
      const entry = tool as {
        readonly name?: unknown;
        readonly inputSchema?: { readonly properties?: unknown };
      };
      if (typeof entry.name !== "string") return [];
      const properties = entry.inputSchema?.properties;
      const nested =
        typeof properties === "object" && properties !== null
          ? Object.fromEntries(
              Object.entries(properties).flatMap(([name, schema]) => {
                const names = objectPropertyNames(schema);
                return names === undefined ? [] : [[name, names] as const];
              }),
            )
          : {};
      return [
        {
          name: entry.name,
          argumentNames:
            typeof properties === "object" && properties !== null ? Object.keys(properties) : [],
          ...(Object.keys(nested).length === 0 ? {} : { nestedArgumentNames: nested }),
        },
      ];
    });
  }).pipe(Effect.scoped);
}

export function runAcpMcpStdioBridge(options: AcpMcpStdioBridgeOptions): Effect.Effect<void> {
  const fetchImplementation = options.fetchImplementation ?? fetch;
  const handshakeTimeoutMs = options.handshakeTimeoutMs ?? 30_000;
  const requestTimeoutMs = options.requestTimeoutMs ?? 60_000;
  const toolCallTimeoutMs = options.toolCallTimeoutMs ?? 15 * 60_000;
  const maxConcurrentRequests = options.maxConcurrentRequests ?? 16;
  return Effect.gen(function* () {
    let sessionId: string | null = null;
    let protocolVersion: string | null = null;
    const running = new Set<Fiber.Fiber<unknown>>();
    const requestPermits = yield* Semaphore.make(maxConcurrentRequests);

    const sessionHeaders = (): Record<string, string> => ({
      authorization: options.authorization,
      ...(sessionId === null ? {} : { "mcp-session-id": sessionId }),
      ...(protocolVersion === null ? {} : { "mcp-protocol-version": protocolVersion }),
    });

    const writeMessage = (message: unknown): Effect.Effect<void> =>
      Effect.sync(() => {
        options.output.write(`${JSON.stringify(message)}\n`);
      });

    const handleServerPayload = Effect.fn("AcpMcpStdioBridge.handleServerPayload")(function* (
      payload: unknown,
    ): Effect.fn.Return<void> {
      for (const entry of Array.isArray(payload) ? payload : [payload]) {
        protocolVersion = protocolVersionOf(entry) ?? protocolVersion;
        yield* writeMessage(entry);
      }
    });

    const respondWithError = (
      requestId: unknown,
      message: string,
      code = -32603,
    ): Effect.Effect<void> =>
      writeMessage({
        jsonrpc: "2.0",
        id: requestId ?? null,
        error: { code, message },
      });

    /** True when the endpoint answered with a 2xx response that was relayed in full. */
    const forward: (
      line: string,
      envelope: JsonRpcEnvelope,
      timeoutMs: number,
    ) => Effect.Effect<boolean> = Effect.fn("AcpMcpStdioBridge.forward")(
      function* (line: string, envelope: JsonRpcEnvelope, _timeoutMs: number) {
        const response = yield* Effect.tryPromise({
          try: (signal) =>
            fetchImplementation(options.endpoint, {
              method: "POST",
              headers: {
                "content-type": "application/json",
                accept: "application/json, text/event-stream",
                ...sessionHeaders(),
              },
              body: line,
              signal,
            }),
          catch: bridgeError,
        });
        sessionId = response.headers.get("mcp-session-id") ?? sessionId;
        if (!response.ok) {
          if (envelope.id !== undefined) {
            yield* respondWithError(
              envelope.id,
              `GOAT MCP endpoint responded with HTTP ${response.status}.`,
            );
          }
          yield* discardResponseBody(response);
          return false;
        }
        yield* Stream.runForEach(responsePayloads(response, bridgeError), handleServerPayload);
        return true;
      },
      (effect, _line, envelope, timeoutMs) =>
        effect.pipe(
          // Interrupting the request aborts its fetch.
          Effect.timeoutOrElse({
            duration: timeoutMs,
            orElse: () =>
              Effect.fail(
                new AcpMcpBridgeError(
                  `GOAT MCP endpoint did not answer within ${timeoutMs / 1000}s.`,
                ),
              ),
          }),
          Effect.catchCause((cause) => {
            if (envelope.id === undefined) return Effect.succeed(false);
            const error = Cause.squash(cause);
            return respondWithError(
              envelope.id,
              `GOAT MCP bridge request failed: ${error instanceof Error ? error.message : String(error)}`,
            ).pipe(Effect.as(false));
          }),
        ),
    );

    // Order only session establishment; SSE responses must bypass it to avoid deadlock. Calls remain concurrent after initialization.
    // The barrier says whether the last handshake step was answered; requests queued behind a
    // failed one are refused instead of sent without a session.
    let sessionBarrier: Effect.Effect<boolean> = Effect.succeed(true);
    let sessionBarrierPending = false;

    const launch = Effect.fn("AcpMcpStdioBridge.launch")(function* (
      task: Effect.Effect<unknown>,
    ): Effect.fn.Return<void> {
      const fiber = yield* Effect.forkChild(Effect.asVoid(task));
      running.add(fiber);
      yield* Effect.forkChild(
        Fiber.await(fiber).pipe(
          Effect.andThen(
            Effect.sync(() => {
              running.delete(fiber);
            }),
          ),
        ),
      );
    });

    const dispatch = Effect.fn("AcpMcpStdioBridge.dispatch")(function* (
      line: string | null,
    ): Effect.fn.Return<void> {
      if (line === null) return yield* respondWithError(null, "Message too large", -32600);
      if (line.trim().length === 0) return;
      const parsed = yield* Effect.try((): unknown => JSON.parse(line)).pipe(Effect.result);
      if (Result.isFailure(parsed)) {
        return yield* respondWithError(null, "Parse error", -32700);
      }
      const envelope = asEnvelope(parsed.success);
      if (envelope === null) return;
      const isResponse = envelope.id !== undefined && ("result" in envelope || "error" in envelope);
      const isSessionHandshake =
        envelope.method === "initialize" || envelope.method === "notifications/initialized";
      if (isResponse) {
        return yield* launch(forward(line, envelope, requestTimeoutMs));
      }
      // Responses and notifications never wait for a permit: a call in flight may need them.
      const isRequest = envelope.id !== undefined;
      if (isRequest && !(yield* Semaphore.takeIfAvailable(requestPermits, 1))) {
        return yield* respondWithError(
          envelope.id,
          `GOAT MCP bridge already has ${maxConcurrentRequests} requests in flight.`,
          -32000,
        );
      }
      const releasePermit = isRequest ? Semaphore.release(requestPermits, 1) : Effect.void;
      if (isSessionHandshake) {
        const prior = sessionBarrier;
        const fiber = yield* Effect.forkChild(
          prior.pipe(
            Effect.andThen(forward(line, envelope, handshakeTimeoutMs)),
            Effect.ensuring(releasePermit),
          ),
        );
        running.add(fiber);
        const barrier = Fiber.await(fiber).pipe(
          Effect.map((exit) => Exit.isSuccess(exit) && exit.value),
        );
        sessionBarrier = barrier;
        sessionBarrierPending = true;
        yield* Effect.forkChild(
          Fiber.await(fiber).pipe(
            Effect.andThen(
              Effect.sync(() => {
                running.delete(fiber);
                if (sessionBarrier === barrier) sessionBarrierPending = false;
              }),
            ),
          ),
        );
        return;
      }
      const timeoutMs = envelope.method === "tools/call" ? toolCallTimeoutMs : requestTimeoutMs;
      const task = sessionBarrierPending
        ? sessionBarrier.pipe(
            Effect.flatMap((established) =>
              established
                ? forward(line, envelope, timeoutMs)
                : isRequest
                  ? respondWithError(envelope.id, "GOAT MCP session handshake did not complete.")
                  : Effect.void,
            ),
          )
        : forward(line, envelope, timeoutMs);
      return yield* launch(task.pipe(Effect.ensuring(releasePermit)));
    });

    const endSession = Effect.suspend(() =>
      sessionId === null
        ? Effect.void
        : endMcpSession(fetchImplementation, options.endpoint, sessionHeaders()),
    );

    yield* Stream.runForEach(
      Stream.fromAsyncIterable(readAcpMcpLines(options.input), bridgeError),
      dispatch,
    ).pipe(Effect.ignoreCause);
    yield* Fiber.awaitAll(running);
    // The ACP agent closed stdin: end the HTTP session it opened instead of leaving it to expire.
    yield* endSession;
  });
}

/**
 * Kept free of heavy imports: it runs on the ACP first-message critical path. `acp-mcp-call`
 * is `goat call` now (cli/agentSurfaceCli.ts).
 */
export async function runAcpMcpBridgeFastPath(): Promise<void> {
  const endpoint = process.env.GOAT_ACP_MCP_ENDPOINT;
  const authorization = process.env.GOAT_ACP_MCP_AUTHORIZATION;
  if (endpoint === undefined || authorization === undefined) {
    process.stderr.write(
      "acp-mcp-bridge requires GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION.\n",
    );
    process.exitCode = 2;
    return;
  }
  // The ACP agent that reads replies may leave first; its stdin EOF still ends the bridge.
  process.stdout.on("error", ignoreClosedPipe);
  await Effect.runPromise(
    runAcpMcpStdioBridge({
      endpoint,
      authorization,
      input: process.stdin,
      output: process.stdout,
    }),
  );
}
