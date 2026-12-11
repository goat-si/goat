import { expect, it } from "@effect/vitest";
import {
  AuthOrchestrationOperateScope,
  EnvironmentId,
  McpAppCallToolResult,
  McpAppReadResourceResult,
  McpAppToolInfo,
  ThreadId,
  TurnItemId,
  WS_METHODS,
  sessionGrantsScope,
} from "@goat2/contracts";
import type { AgentSurfaceErrorCode } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { GOAT2_PHONE_FRAME_POLICY_SCOPES, isGoat2PhoneLocalOnlyRpcMethod } from "./phonePolicy.ts";
import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { encodeScopedTurnItemId } from "./threadProjection.ts";

const target = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("machine"),
  label: "Machine",
  connectionId: "pen",
  nodeId: "node",
  noisePub: "key",
  relays: [],
  phoneKeyRef: "ref",
});
const prepared = {
  environmentId: target.environmentId,
  label: target.label,
  target,
  httpBaseUrl: "http://pen.invalid",
  socketUrl: "ws://pen.invalid/ws",
  httpAuthorization: null,
};

const MCP_APP_METHODS = [
  WS_METHODS.mcpAppsCallTool,
  WS_METHODS.mcpAppsToolInfo,
  WS_METHODS.mcpAppsReadResource,
  WS_METHODS.mcpAppsUpdateModelContext,
] as const;

const threadId = ThreadId.make("t-1");
const itemId = TurnItemId.make("item-app");

type HostCommand = NonNullable<NonNullable<Parameters<typeof makeHostDouble>[0]>["command"]>;

const appHost = (command?: HostCommand) =>
  makeHostDouble({
    command:
      command ??
      ((frame) => {
        if (frame.type !== "mcp_app_request") return { type: "command_result", ok: true };
        switch (frame.request.op) {
          case "call_tool":
            return {
              type: "command_result",
              ok: true,
              value: {
                mcpCallTool: {
                  content: [{ type: "text", text: "sum is 3" }],
                  structuredContent: { sum: 3 },
                  isError: false,
                },
              },
            };
          case "tool_info":
            return {
              type: "command_result",
              ok: true,
              value: {
                mcpToolInfo: {
                  callable: true,
                  readOnly: true,
                  title: "Add",
                  tool: { name: "add", inputSchema: { type: "object" } },
                },
              },
            };
          case "read_resource":
            return {
              type: "command_result",
              ok: true,
              value: { mcpReadResource: { contents: [{ uri: "ui://app/index.html", text: "<p>hi</p>" }] } },
            };
          case "update_model_context":
            return { type: "command_result", ok: true };
        }
      }),
  });

const inSession = <A>(
  host: ReturnType<typeof makeHostDouble>,
  body: (client: Effect.Success<ReturnType<typeof makeGoat2RpcSession>>["client"]) => Effect.Effect<A, unknown>,
) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        return yield* body(session.client);
      }),
    ),
  );

const appRequests = (host: ReturnType<typeof makeHostDouble>) =>
  host.sent.filter((frame) => frame.type === "mcp_app_request");

it("each MCP App method sends one mcp_app_request and decodes the host's answer", async () => {
  const host = appHost();
  const result = await inSession(host, (client) =>
    Effect.gen(function* () {
      const call = yield* client[WS_METHODS.mcpAppsCallTool]({ threadId, itemId, name: "add", arguments: { a: 1, b: 2 } });
      const info = yield* client[WS_METHODS.mcpAppsToolInfo]({ threadId, itemId, name: "add" });
      const resource = yield* client[WS_METHODS.mcpAppsReadResource]({ threadId, itemId, uri: "ui://app/index.html" });
      const context = yield* client[WS_METHODS.mcpAppsUpdateModelContext]({
        threadId,
        itemId,
        conversationThreadId: ThreadId.make("t-conversation"),
        content: [{ type: "text", text: "picked 3" }],
        structuredContent: { picked: 3 },
      });
      return { call, info, resource, context };
    }),
  );
  expect(Schema.decodeUnknownSync(McpAppCallToolResult)(result.call)).toEqual({
    content: [{ type: "text", text: "sum is 3" }],
    structuredContent: { sum: 3 },
    isError: false,
  });
  expect(Schema.decodeUnknownSync(McpAppToolInfo)(result.info)).toEqual({
    callable: true,
    readOnly: true,
    title: "Add",
    tool: { name: "add", inputSchema: { type: "object" } },
  });
  expect(Schema.decodeUnknownSync(McpAppReadResourceResult)(result.resource)).toEqual({
    contents: [{ uri: "ui://app/index.html", text: "<p>hi</p>" }],
  });
  expect(result.context).toBeUndefined();
  expect(appRequests(host)).toEqual([
    expect.objectContaining({ threadId: "t-1", itemId: "item-app", request: { op: "call_tool", name: "add", arguments: { a: 1, b: 2 } } }),
    expect.objectContaining({ threadId: "t-1", itemId: "item-app", request: { op: "tool_info", name: "add" } }),
    expect.objectContaining({ threadId: "t-1", itemId: "item-app", request: { op: "read_resource", uri: "ui://app/index.html" } }),
    expect.objectContaining({
      threadId: "t-1",
      itemId: "item-app",
      request: {
        op: "update_model_context",
        conversationThreadId: "t-conversation",
        content: [{ type: "text", text: "picked 3" }],
        structuredContent: { picked: 3 },
      },
    }),
  ]);
});

it("clearing the model context sends no content fields, and a run-scoped item id goes out as the raw item id", async () => {
  const host = appHost();
  await inSession(host, (client) =>
    Effect.gen(function* () {
      yield* client[WS_METHODS.mcpAppsUpdateModelContext]({
        threadId,
        itemId,
        conversationThreadId: threadId,
      });
      yield* client[WS_METHODS.mcpAppsToolInfo]({
        threadId,
        itemId: TurnItemId.make(encodeScopedTurnItemId("run-2", "item-app")),
        name: "add",
      });
    }),
  );
  expect(appRequests(host).map((frame) => [frame.itemId, frame.request])).toEqual([
    ["item-app", { op: "update_model_context", conversationThreadId: "t-1" }],
    ["item-app", { op: "tool_info", name: "add" }],
  ]);
});

it("maps a host refusal onto McpAppRequestError, keeping a reason v1 knows and never the host's message", async () => {
  const refusal = (code: AgentSurfaceErrorCode, reason: string): ReturnType<HostCommand> => ({
    type: "command_result",
    ok: false,
    error: { code, reason, message: "engine said: /private/path/secret-detail", retryable: false },
  });
  const reasons = new Map<string, ReturnType<HostCommand>>([
    ["stopped", refusal("failed_precondition", "session-stopped")],
    ["not-app", refusal("not_found", "not-an-app")],
    ["not-callable", refusal("failed_precondition", "tool-not-callable")],
    ["unknown", refusal("internal", "engine_crashed")],
  ]);
  const host = appHost((frame) =>
    frame.type === "mcp_app_request" && frame.request.op === "call_tool"
      ? reasons.get(frame.request.name)
      : { type: "command_result", ok: true },
  );
  const errors = await inSession(host, (client) =>
    Effect.forEach(["stopped", "not-app", "not-callable", "unknown"], (name) =>
      Effect.flip(client[WS_METHODS.mcpAppsCallTool]({ threadId, itemId, name, arguments: {} })),
    ),
  );
  expect(errors.map((error) => [(error as { _tag?: string })._tag, (error as { reason?: string }).reason])).toEqual([
    ["McpAppRequestError", "session-stopped"],
    ["McpAppRequestError", "not-an-app"],
    ["McpAppRequestError", "tool-not-callable"],
    ["McpAppRequestError", "request-failed"],
  ]);
  for (const error of errors) {
    expect((error as { threadId?: string }).threadId).toBe("t-1");
    expect(String((error as Error).message)).not.toContain("secret-detail");
  }
});

it("maps a refused scope to EnvironmentAuthorizationError and an answer without its result to request-failed", async () => {
  const host = appHost((frame) =>
    frame.type !== "mcp_app_request"
      ? { type: "command_result", ok: true }
      : frame.request.op === "call_tool"
        ? {
            type: "command_result",
            ok: false,
            error: { code: "permission_denied", reason: "not_authorized", message: "scope", retryable: false },
          }
        : { type: "command_result", ok: true },
  );
  const [denied, empty] = await inSession(host, (client) =>
    Effect.all([
      Effect.flip(client[WS_METHODS.mcpAppsCallTool]({ threadId, itemId, name: "add", arguments: {} })),
      Effect.flip(client[WS_METHODS.mcpAppsReadResource]({ threadId, itemId, uri: "ui://app/index.html" })),
    ]),
  );
  expect(denied).toMatchObject({ _tag: "EnvironmentAuthorizationError", requiredScope: AuthOrchestrationOperateScope });
  expect(empty).toMatchObject({ _tag: "McpAppRequestError", reason: "request-failed", threadId: "t-1" });
});

it("refuses an app on another machine's thread with a clear error and sends nothing", async () => {
  const host = appHost();
  const remote = ThreadId.make(encodeRemoteMachineThreadId("studio", "t-9"));
  const errors = await inSession(host, (client) =>
    Effect.all([
      Effect.flip(client[WS_METHODS.mcpAppsCallTool]({ threadId: remote, itemId, name: "add", arguments: {} })),
      Effect.flip(client[WS_METHODS.mcpAppsToolInfo]({ threadId: remote, itemId, name: "add" })),
      Effect.flip(client[WS_METHODS.mcpAppsReadResource]({ threadId: remote, itemId, uri: "ui://app/index.html" })),
      Effect.flip(
        client[WS_METHODS.mcpAppsUpdateModelContext]({ threadId: remote, itemId, conversationThreadId: remote }),
      ),
    ]),
  );
  for (const error of errors) {
    expect(error).toMatchObject({ _tag: "McpAppRequestError", threadId: remote });
    expect((error as Error).message).toMatch(/studio/);
    expect((error as Error).message).toMatch(/isn't available/);
  }
  // A local thread whose conversation is remote is refused too: the frame cannot name another machine.
  const mixed = await inSession(host, (client) =>
    Effect.flip(client[WS_METHODS.mcpAppsUpdateModelContext]({ threadId, itemId, conversationThreadId: remote })),
  );
  expect(mixed).toMatchObject({ _tag: "McpAppRequestError" });
  expect(appRequests(host)).toEqual([]);
});

it("keeps the MCP App methods open on a paired phone, which holds orchestration:operate", async () => {
  for (const method of MCP_APP_METHODS) expect(isGoat2PhoneLocalOnlyRpcMethod(method), method).toBe(false);
  // The host allows mcp_app_request on phone sockets under orchestration:operate.
  expect(GOAT2_PHONE_FRAME_POLICY_SCOPES.has(AuthOrchestrationOperateScope)).toBe(true);
  const host = appHost();
  const state = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        if (session.sessionState === undefined) throw new Error("the GOAT 2 session reports its scopes");
        return yield* session.sessionState;
      }),
    ),
  );
  expect(sessionGrantsScope(state, AuthOrchestrationOperateScope)).toBe(true);
});
