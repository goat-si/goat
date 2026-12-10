import { describe, expect, it } from "vitest";
import { workEntryToolSummary } from "./toolPresentation.ts";

describe("workEntryToolSummary", () => {
  it("shows the server's one-line outcome for a row, and nothing that isn't one line", () => {
    expect(
      workEntryToolSummary({ type: "dynamic_tool", toolSummary: " 2 confirmed · 820 ms " }),
    ).toBe("2 confirmed · 820 ms");
    for (const toolSummary of [undefined, "", "two\nlines", "x".repeat(201), 3])
      expect(workEntryToolSummary({ type: "dynamic_tool", toolSummary })).toBeUndefined();
    expect(workEntryToolSummary(undefined)).toBeUndefined();
  });
});
