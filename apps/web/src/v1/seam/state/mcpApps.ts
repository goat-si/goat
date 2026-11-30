// Seam (P3-R): replaces v1 apps/web/src/state/mcpApps.ts @916b5ccc1b2 (createMcpAppEnvironmentAtoms over the
// environment's mcpApps RPCs, client-runtime state/mcpApps.ts). GOAT 2 sends the same four requests as one frame,
// mcp_app_request {threadId, itemId, request: call_tool | tool_info | read_resource | update_model_context} (goat2-contracts
// mcp_app.rs, P3-C 6f1c1471), answered by the host from the live engine session that produced the app; results come
// back as commandValue.mcpCallTool / mcpToolInfo / mcpReadResource. A refusal's reason is v1's McpAppRequestErrorReason,
// shown with v1's own sentence (contracts mcpApps.ts McpAppRequestError.message); the host's message is never shown.
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import type {
  EnvironmentId,
  McpAppCallToolInput,
  McpAppCallToolResult,
  McpAppReadResourceInput,
  McpAppReadResourceResult,
  McpAppToolInfo,
  McpAppToolInfoInput,
  McpAppUpdateModelContextInput,
} from "@goat/contracts";
import type { HostClient } from "../../../host/client.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems.ts";

type Target<I> = { readonly environmentId: EnvironmentId; readonly input: I };

/** v1 McpAppRequestError.message by reason (contracts mcpApps.ts @916b5ccc1b2). */
export function mcpAppRequestErrorText(reason: string | undefined): string {
  switch (reason) {
    case "not-an-app":
      return "This tool call has no MCP app.";
    case "provider-unsupported":
      return "This thread's provider cannot run MCP app requests.";
    case "session-stopped":
      return "The app's thread is not running. Send a message in the thread that created it to use the app again.";
    case "tool-not-callable":
      return "This app cannot call that tool.";
    case "unsupported-content":
      return "Only text and structured content are supported.";
    case "not_connected":
    case "disconnected":
    case "no_answer":
      return "Not connected to this Mac's GOAT.";
    default:
      return "The app's MCP server request failed.";
  }
}

type Request =
  | { readonly op: "call_tool"; readonly name: string; readonly arguments: Record<string, unknown> }
  | { readonly op: "tool_info"; readonly name: string }
  | { readonly op: "read_resource"; readonly uri: string }
  | { readonly op: "update_model_context"; readonly conversationThreadId: string; readonly content?: ReadonlyArray<unknown>; readonly structuredContent?: Record<string, unknown> };

/** One request through the host; the value's field for this op, or a v1 error sentence. */
export async function sendMcpAppRequest(client: HostClient | null, threadId: string, itemId: string, request: Request): Promise<unknown> {
  if (client === null) throw new Error(mcpAppRequestErrorText("not_connected"));
  const result = await client.command({ type: "mcp_app_request", threadId, itemId, request } as never);
  if (!result.ok) throw new Error(mcpAppRequestErrorText(result.error?.reason));
  const value = (result.value ?? {}) as Record<string, unknown>;
  switch (request.op) {
    case "call_tool":
      return value.mcpCallTool;
    case "tool_info":
      return value.mcpToolInfo;
    case "read_resource":
      return value.mcpReadResource;
    case "update_model_context":
      return undefined;
  }
}

function command<I, A>(label: string, toRequest: (input: I) => Request): AtomCommand<Target<I>, A, Error> {
  return {
    label,
    run: async (_registry, target) => {
      const input = target.input as I & { readonly threadId: string; readonly itemId: string };
      try {
        const value = await sendMcpAppRequest(appAtomRegistry.get(timelineHostAtom), input.threadId, input.itemId, toRequest(input));
        return AsyncResult.success(value as A);
      } catch (e) {
        return AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))));
      }
    },
  };
}

const toolInfoFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as McpAppToolInfoInput;
  return Atom.make((get): AsyncResult.AsyncResult<McpAppToolInfo, Error> => {
    let cancelled = false;
    get.addFinalizer(() => { cancelled = true; });
    sendMcpAppRequest(appAtomRegistry.get(timelineHostAtom), input.threadId, input.itemId, { op: "tool_info", name: input.name }).then(
      (value) => { if (!cancelled) get.setSelf(AsyncResult.success(value as McpAppToolInfo)); },
      (e: unknown) => { if (!cancelled) get.setSelf(AsyncResult.failure(Cause.fail(e instanceof Error ? e : new Error(String(e))))); },
    );
    return AsyncResult.initial(true);
  });
});

export const mcpAppEnvironment = {
  callTool: command<McpAppCallToolInput, McpAppCallToolResult>("environment-command:mcp-apps:call-tool", (i) => ({ op: "call_tool", name: i.name, arguments: i.arguments as Record<string, unknown> })),
  toolInfo: command<McpAppToolInfoInput, McpAppToolInfo>("environment-command:mcp-apps:tool-info", (i) => ({ op: "tool_info", name: i.name })),
  /** The tool definition an app reads from its host context. */
  toolInfoQuery: (target: Target<McpAppToolInfoInput>) => toolInfoFamily(JSON.stringify(target.input)),
  readResource: command<McpAppReadResourceInput, McpAppReadResourceResult>("environment-command:mcp-apps:read-resource", (i) => ({ op: "read_resource", uri: i.uri })),
  updateModelContext: command<McpAppUpdateModelContextInput, void>("environment-command:mcp-apps:update-model-context", (i) => ({
    op: "update_model_context",
    conversationThreadId: i.conversationThreadId,
    ...(i.content !== undefined ? { content: i.content } : {}),
    ...(i.structuredContent !== undefined ? { structuredContent: i.structuredContent as Record<string, unknown> } : {}),
  })),
};
