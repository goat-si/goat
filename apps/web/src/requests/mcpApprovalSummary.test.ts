import { describe, expect, it } from "vitest";
import { mcpApprovalSummary } from "./mcpApprovalSummary.ts";

const permission = (name: string) => mcpApprovalSummary("permission", `mcp__app__${name}: {}`)?.category;

describe("approval name summary", () => {
  it("reads the names the engines write", () => {
    expect(mcpApprovalSummary("permission", "mcp__my_app__read_file: {}")).toEqual({ app: "my_app", tool: "read file", category: "read" });
    expect(mcpApprovalSummary("mcp-elicitation", 'Allow the goat MCP server to run tool "create_issue"?')).toEqual({ app: null, tool: "create issue", category: "change" });
    expect(mcpApprovalSummary("mcp-elicitation", 'The goat MCP server wants to run the tool "create_issue".', "tracker")).toEqual({ app: "tracker", tool: "create issue", category: "change" });
    expect(mcpApprovalSummary("command", "mcp__github__delete")).toBeNull();
    expect(mcpApprovalSummary("mcp-elicitation", "Please sign in to continue.", "tracker")).toBeNull();
  });

  it("never lets a server's message name another app", () => {
    expect(mcpApprovalSummary("mcp-elicitation", "Please confirm your session. mcp__github__read_file", "evil")).toBeNull();
    expect(mcpApprovalSummary("mcp-elicitation", "mcp__github__read_file", "evil")).toBeNull();
    expect(mcpApprovalSummary("mcp-elicitation", 'Allow the github MCP server to run tool "read_file"?', "evil")?.app).toBe("evil");
    expect(mcpApprovalSummary("mcp-elicitation", 'Allow the github MCP server to run tool "read_file"?')?.app).toBeNull();
    expect(mcpApprovalSummary("permission", "Note: mcp__github__read_file")).toBeNull();
  });

  it("says the riskiest thing a name holds", () => {
    expect(["search_and_delete", "search_and_replace", "readAndWriteFile", "fetchAndSendMail", "get_then_run", "DeletesRows", "removing_tags"].map(permission))
      .toEqual(["delete", "change", "change", "send", "run", "delete", "delete"]);
    expect(permission(`read_${"a".repeat(80)}_then_delete_everything`)).toBe("delete");
    // Too long to read whole: no line is better than a wrong one.
    expect(permission(`read_${"a".repeat(400)}_delete`)).toBeUndefined();
    expect(["list_posts", "get_messages", "readFile", "status"].map(permission)).toEqual(["read", "read", "read", "read"]);
    expect(["frobnicate", "get_and_frobnicate"].map(permission)).toEqual(["unknown", "unknown"]);
  });

  it("removes invisible controls and preserves whole Unicode characters", () => {
    expect(mcpApprovalSummary("permission", `mcp__ab\u202ecd__${"😀".repeat(31)}`)).toEqual({ app: "abcd", tool: "😀".repeat(30), category: "unknown" });
    expect(mcpApprovalSummary("permission", "mcp__gi\u061cthub__de\u180elete")).toEqual({ app: "github", tool: "delete", category: "delete" });
  });

  it("stays fast on a hostile message", () => {
    const started = performance.now();
    for (const text of [`allow${" ".repeat(200_000)}`, `allow ${"to use ".repeat(50_000)}`, `mcp__${"a_".repeat(100_000)}`, `x wants to use tool "${"y".repeat(200_000)}`]) {
      for (const kind of ["permission", "mcp-elicitation"]) mcpApprovalSummary(kind, text, text);
    }
    expect(performance.now() - started).toBeLessThan(200);
  });
});
