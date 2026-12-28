import { describe, expect, it } from "vitest";

import { seededTextCases } from "./__tests__/seededTextCases.ts";
import {
  normalizeGoatMcpToolLabel,
  stripGoatMcpCompletionSuffix,
} from "./goatMcpToolLabel.ts";

const ORIGINAL_COMPLETION_SUFFIX = /\s+(?:complete|completed)\s*$/i;

describe("linear MCP completion-suffix trimming", () => {
  it("matches the original regex on fixed and seeded inputs", () => {
    const fixed = [
      "",
      "complete",
      " complete",
      "task COMPLETE",
      "task completed\u2003\n",
      "task  \n completed  ",
      "task incomplete",
      "task completed\u0001",
      "완료 COMPLETE\ufeff",
      "🌐 completed",
    ];
    const random = seededTextCases(0x789a0123, [
      "a",
      "c",
      "o",
      "m",
      "p",
      "l",
      "e",
      "t",
      "d",
      "C",
      "E",
      " ",
      "\n",
      "\u2003",
      "é",
      "🌐",
    ]);
    for (const value of [...fixed, ...random]) {
      expect(stripGoatMcpCompletionSuffix(value), JSON.stringify(value)).toBe(
        value.replace(ORIGINAL_COMPLETION_SUFFIX, ""),
      );
    }
  });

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
