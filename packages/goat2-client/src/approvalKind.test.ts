import { describe, expect, it } from "vitest";
import { approvalRequestKind } from "./approvalKind.ts";

describe("approvalRequestKind", () => {
  it("keeps the kinds a decision UI knows and asks anything else as a permission", () => {
    const known = ["command", "file-read", "file-change", "mcp-elicitation", "permission"];
    expect(known.map(approvalRequestKind)).toEqual(known);
    expect(approvalRequestKind("network")).toBe("permission");
    expect(approvalRequestKind("")).toBe("permission");
  });
});
