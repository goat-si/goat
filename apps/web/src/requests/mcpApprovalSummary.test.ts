import { describe, expect, it } from "vitest";
import { mcpApprovalSummary } from "./mcpApprovalSummary.ts";

describe("approval name summary", () => {
  it("extracts real engine names and gives the riskiest interpretation", () => {
    expect(mcpApprovalSummary("permission", "mcp__github__search_and_delete: {}", null, null)).toEqual({ app: "github", tool: "search and delete", category: "delete" });
    expect(mcpApprovalSummary("permission", "mcp__my_app__read_file: {}", null, null)).toEqual({ app: "my_app", tool: "read file", category: "read" });
    expect(mcpApprovalSummary("permission", 'Use "create_issue"', null, "GitHub")).toEqual({ app: "GitHub", tool: "create issue", category: "change" });
    expect(mcpApprovalSummary("mcp-elicitation", "Allow ChatGPT to use GitHub?", null, "GitHub")).toBeNull();
    expect(mcpApprovalSummary("command", "mcp__github__delete", null, null)).toBeNull();
  });
  it("removes invisible controls and preserves whole Unicode characters", () => {
    expect(mcpApprovalSummary("permission", `mcp__ab\u202ecd__${"😀".repeat(31)}`, null, null)).toEqual({ app: "abcd", tool: "😀".repeat(30), category: "unknown" });
    expect(mcpApprovalSummary("permission", "mcp__gi\u061cthub__de\u180elete", null, null)).toEqual({ app: "github", tool: "delete", category: "delete" });
  });
});
