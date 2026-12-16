import { describe, expect, it } from "vitest";
import { approvalRequestKind, isCodexHooksApproval } from "./approvalKind.ts";

describe("approvalRequestKind", () => {
  it("keeps the kinds a decision UI knows and asks anything else as a permission", () => {
    const known = ["command", "file-read", "file-change", "mcp-elicitation", "permission"];
    expect(known.map(approvalRequestKind)).toEqual(known);
    expect(approvalRequestKind("network")).toBe("permission");
    // The Codex hook notice stays a plain permission for clients without a hook panel (the phone).
    expect(approvalRequestKind("codex-hooks")).toBe("permission");
    expect(approvalRequestKind("")).toBe("permission");
  });
});

describe("isCodexHooksApproval", () => {
  it("recognizes explicit kinds and Codex summaries without matching other drivers", () => {
    expect(isCodexHooksApproval({ requestKind: "codex-hooks" })).toBe(true);
    expect(isCodexHooksApproval({ driver: "codex", summary: "Codex hooks need approval: 7 hooks changed" })).toBe(true);
    expect(isCodexHooksApproval({ driver: "other", summary: "Codex hooks need approval: 7 hooks changed" })).toBe(false);
    expect(isCodexHooksApproval({ driver: "codex", summary: "Other approval" })).toBe(false);
    expect(isCodexHooksApproval({})).toBe(false);
  });
});
