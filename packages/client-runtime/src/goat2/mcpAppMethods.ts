import {
  AuthOrchestrationOperateScope,
  EnvironmentAuthorizationError,
  McpAppCallToolResult,
  McpAppReadResourceResult,
  McpAppRequestError,
  McpAppRequestErrorReason,
  McpAppToolInfo,
  ThreadId,
  WS_METHODS,
  type McpAppCallToolInput,
  type McpAppReadResourceInput,
  type McpAppToolInfoInput,
  type McpAppUpdateModelContextInput,
} from "@goat2/contracts";
import { remoteThreadOp, remoteThreadOpRefusal, type JsonValue, type McpAppRequestBody } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { decodeRemoteMachineThreadId, wireThread } from "./remoteThreadIdentity.ts";
import { decodeScopedTurnItemId } from "./threadProjection.ts";
import type { Goat2Wire } from "./threadRegistry.ts";
import { Goat2CommandError } from "./wire.ts";

/**
 * MCP App requests on a GOAT 2 host: each v1 `mcpApps.*` call is one `mcp_app_request` frame whose
 * `request.op` names the call; the host answers in `command_result` (`mcpCallTool`, `mcpToolInfo`,
 * `mcpReadResource`; a context update answers ok) and refuses with a v1 reason in `commandError.reason`.
 */

type McpAppError = McpAppRequestError | EnvironmentAuthorizationError;

const isKnownReason = Schema.is(McpAppRequestErrorReason);

/** A v1 error with its own message; the reason keeps the error inside the v1 contract. */
function refusal(threadId: string, message: string): McpAppRequestError {
  const error = new McpAppRequestError({ threadId: ThreadId.make(threadId), reason: "provider-unsupported" });
  Object.defineProperty(error, "message", { value: message, enumerable: false, configurable: true });
  return error;
}

/**
 * The frame has no machine field, so a thread on another machine (or a conversation there) would reach the paired
 * host as a foreign id. Refuse it before anything is sent.
 */
function remoteRefusal(wire: Goat2Wire, threadId: string, conversationThreadId?: string): McpAppRequestError | null {
  const remoteId = [threadId, conversationThreadId].find(
    (id): id is string => id !== undefined && decodeRemoteMachineThreadId(id) !== null,
  );
  if (remoteId === undefined) return null;
  const machine = wireThread(remoteId, wire).machine;
  const machineName = machine?.name || machine?.nodeId || "another machine";
  const op = remoteThreadOp("mcp_app_request");
  return refusal(
    threadId,
    op?.remote === "unsupported"
      ? remoteThreadOpRefusal(op, machineName)
      : `Using app views of a thread on ${machineName} isn't available from here yet.`,
  );
}

function mapMcpAppError(threadId: string, error: unknown): McpAppError {
  if (error instanceof McpAppRequestError || error instanceof EnvironmentAuthorizationError) return error;
  if (error instanceof Goat2CommandError) {
    if (error.code === "permission_denied") {
      return new EnvironmentAuthorizationError({
        message: "This connection is not allowed to use MCP apps.",
        requiredScope: AuthOrchestrationOperateScope,
      });
    }
    // The host's message can name internals; the v1 reason carries its own message.
    return new McpAppRequestError({
      threadId: ThreadId.make(threadId),
      reason: isKnownReason(error.reason) ? error.reason : "request-failed",
    });
  }
  return new McpAppRequestError({ threadId: ThreadId.make(threadId), reason: "request-failed", cause: error });
}

function sendMcpAppRequest(
  wire: Goat2Wire,
  input: { readonly threadId: string; readonly itemId: string },
  request: McpAppRequestBody,
) {
  const conversationThreadId = request.op === "update_model_context" ? request.conversationThreadId : undefined;
  const remote = remoteRefusal(wire, input.threadId, conversationThreadId);
  if (remote !== null) return Effect.fail(remote);
  // A run-scoped id is this client's projection of a reused item id; the host knows the raw one.
  const itemId = decodeScopedTurnItemId(input.itemId)?.itemId ?? input.itemId;
  return wire
    .command({ type: "mcp_app_request", threadId: input.threadId, itemId, request })
    .pipe(Effect.mapError((error) => mapMcpAppError(input.threadId, error)));
}

/** Decodes the host's answer into the v1 result; a missing or malformed one is a failed request. */
function decodeAnswer<S extends Schema.Top>(schema: S, threadId: string, value: unknown) {
  const decoded = Schema.decodeUnknownOption(schema as never)(value) as Option.Option<S["Type"]>;
  return Option.isSome(decoded)
    ? Effect.succeed(decoded.value)
    : Effect.fail(new McpAppRequestError({ threadId: ThreadId.make(threadId), reason: "request-failed" }));
}

export function callGoat2McpAppTool(wire: Goat2Wire, input: McpAppCallToolInput) {
  return sendMcpAppRequest(wire, input, { op: "call_tool", name: input.name, arguments: input.arguments }).pipe(
    Effect.flatMap((value) => decodeAnswer(McpAppCallToolResult, input.threadId, value?.mcpCallTool)),
  );
}

export function readGoat2McpAppToolInfo(wire: Goat2Wire, input: McpAppToolInfoInput) {
  return sendMcpAppRequest(wire, input, { op: "tool_info", name: input.name }).pipe(
    Effect.flatMap((value) => decodeAnswer(McpAppToolInfo, input.threadId, value?.mcpToolInfo)),
  );
}

export function readGoat2McpAppResource(wire: Goat2Wire, input: McpAppReadResourceInput) {
  return sendMcpAppRequest(wire, input, { op: "read_resource", uri: input.uri }).pipe(
    Effect.flatMap((value) => decodeAnswer(McpAppReadResourceResult, input.threadId, value?.mcpReadResource)),
  );
}

export function updateGoat2McpAppModelContext(wire: Goat2Wire, input: McpAppUpdateModelContextInput) {
  return sendMcpAppRequest(wire, input, {
    op: "update_model_context",
    conversationThreadId: input.conversationThreadId,
    // v1 keeps app content as unknown JSON; the frame types it as JSON values.
    ...(input.content !== undefined ? { content: [...input.content] as Array<JsonValue> } : {}),
    ...(input.structuredContent !== undefined ? { structuredContent: input.structuredContent } : {}),
  }).pipe(Effect.asVoid);
}

export const registerGoat2McpAppMethods = () => ({
  [WS_METHODS.mcpAppsCallTool]: (wire: Goat2Wire, input: unknown) =>
    callGoat2McpAppTool(wire, input as McpAppCallToolInput),
  [WS_METHODS.mcpAppsToolInfo]: (wire: Goat2Wire, input: unknown) =>
    readGoat2McpAppToolInfo(wire, input as McpAppToolInfoInput),
  [WS_METHODS.mcpAppsReadResource]: (wire: Goat2Wire, input: unknown) =>
    readGoat2McpAppResource(wire, input as McpAppReadResourceInput),
  [WS_METHODS.mcpAppsUpdateModelContext]: (wire: Goat2Wire, input: unknown) =>
    updateGoat2McpAppModelContext(wire, input as McpAppUpdateModelContextInput),
});
