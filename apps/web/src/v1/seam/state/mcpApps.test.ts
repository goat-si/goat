import { describe, expect, it } from "vitest";
// P3-R: the McpApp request seam (seam state/mcpApps.ts) over the host's mcp_app_request frame.
import type { HostClient } from "../../host/client.ts";
import { sendMcpAppRequest } from "./mcpApps.ts";

const client = (answer: (frame: Record<string, unknown>) => unknown, sent: Record<string, unknown>[] = []) =>
  ({ command: async (frame: Record<string, unknown>) => { sent.push(frame); return answer(frame); } }) as unknown as HostClient;

describe("sendMcpAppRequest", () => {
  it("sends one mcp_app_request per op and returns that op's value", async () => {
    const sent: Record<string, unknown>[] = [];
    const c = client(() => ({ ok: true, value: { mcpCallTool: { content: [{ type: "text", text: "hi" }] }, mcpToolInfo: { callable: true, readOnly: false }, mcpReadResource: { contents: [] } } }), sent);
    expect(await sendMcpAppRequest(c, "t", "i", { op: "call_tool", name: "refresh", arguments: { a: 1 } })).toEqual({ content: [{ type: "text", text: "hi" }] });
    expect(await sendMcpAppRequest(c, "t", "i", { op: "tool_info", name: "refresh" })).toEqual({ callable: true, readOnly: false });
    expect(await sendMcpAppRequest(c, "t", "i", { op: "read_resource", uri: "ui://x" })).toEqual({ contents: [] });
    expect(await sendMcpAppRequest(c, "t", "i", { op: "update_model_context", conversationThreadId: "t" })).toBeUndefined();
    expect(sent[0]).toEqual({ type: "mcp_app_request", threadId: "t", itemId: "i", request: { op: "call_tool", name: "refresh", arguments: { a: 1 } } });
  });
  it("a refusal shows v1's sentence for its reason, never the host's message", async () => {
    const refusing = (reason: string) => client(() => ({ ok: false, error: { code: "x", reason, message: "internal note /private/x", retryable: false } }));
    await expect(sendMcpAppRequest(refusing("session-stopped"), "t", "i", { op: "tool_info", name: "x" })).rejects.toThrow("The app's thread is not running.");
    await expect(sendMcpAppRequest(refusing("tool-not-callable"), "t", "i", { op: "tool_info", name: "x" })).rejects.toThrow("This app cannot call that tool.");
    await expect(sendMcpAppRequest(refusing("internal"), "t", "i", { op: "tool_info", name: "x" })).rejects.toThrow("The app's MCP server request failed.");
    await expect(sendMcpAppRequest(null, "t", "i", { op: "tool_info", name: "x" })).rejects.toThrow("Not connected to this Mac's GOAT.");
  });
});
