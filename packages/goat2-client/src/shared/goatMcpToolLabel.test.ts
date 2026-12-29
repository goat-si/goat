import { describe, expect, it } from "vitest";

import {
  normalizeGoatMcpToolLabel,
  stripGoatMcpCompletionSuffix,
} from "./goatMcpToolLabel.ts";

describe("linear MCP completion-suffix trimming", () => {
  it("preserves normalized labels and MCP name extraction", () => {
    expect(normalizeGoatMcpToolLabel("Run mcp_server_tool completed ")).toBe("mcp_server_tool");
    expect(normalizeGoatMcpToolLabel("Running mcp_server_tool? COMPLETE\n")).toBe(
      "mcp_server_tool",
    );
    expect(normalizeGoatMcpToolLabel("task incomplete")).toBe("task incomplete");
  });

  it("bounds suffix scans on 65,000-character hostile inputs", () => {
    const cases = [
      " ".repeat(65_000) + "complete",
      "\n".repeat(65_000) + "\u0001",
      " ".repeat(65_000) + "completed" + "\u2003".repeat(8),
    ];
    for (const hostile of cases) {
      const meter = { steps: 0 };
      stripGoatMcpCompletionSuffix(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});
