import { describe, expect, it } from "vite-plus/test";
import {
  GOAT_MCP_TOOL_NAMES,
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
  resolveGoatMcpToolDefinition,
  resolveGoatMcpToolId,
  resolveGoatMcpToolPresentation,
} from "./goatMcpToolPresentation.ts";

describe("@goat2/shared/goatMcpToolPresentation Universal Code Mode", () => {
  it("registers goat_run, goat_code_run, and code.run in GOAT_MCP_TOOL_NAMES alongside v1 tools", () => {
    expect(GOAT_MCP_TOOL_NAMES.has("goat_run")).toBe(true);
    expect(GOAT_MCP_TOOL_NAMES.has("goat_code_run")).toBe(true);
    expect(GOAT_MCP_TOOL_NAMES.has("code.run")).toBe(true);
    expect(GOAT_MCP_TOOL_NAMES.has("goat_screen_run")).toBe(true);
    expect(GOAT_MCP_TOOL_NAMES.has("goat_call")).toBe(true);
  });

  it.each([
    ["goat_run", "goat_run"],
    ["goat__goat_run", "goat_run"],
    ["mcp__goat__goat_run", "goat_run"],
    ["mcp_goat_goat_run", "goat_run"],
    ["goat.goat_run", "goat_run"],
    ["goat:goat_run", "goat_run"],
    ["goat · goat_run", "goat_run"],
    ["goat-thread1_goat_run", "goat_run"],
    ["Run mcp_goat_goat_run", "goat_run"],
    ["Run mcp_goat_goat_run?", "goat_run"],
    ["goat_run completed", "goat_run"],
    ["goat_code_run", "goat_code_run"],
    ["mcp__goat__goat_code_run", "goat_code_run"],
    ["mcp_goat_goat_code_run", "goat_code_run"],
    ["goat__goat_code_run", "goat_code_run"],
    ["code.run", "code.run"],
    ["goat.code.run", "code.run"],
    ["mcp__goat__code.run", "code.run"],
  ])("resolves %s as code mode (%s -> shipped goat_run)", (rawName, expectedId) => {
    expect(resolveGoatMcpToolId(rawName)).toBe(expectedId);
    expect(resolveGoatMcpShippedToolId(rawName)).toBe("goat_run");
    expect(resolveGoatMcpToolDefinition(rawName)).toEqual({
      displayName: "Run code mode",
      labels: ["Run", "Running", "Ran", "code mode"],
      icon: "t3-code",
      summaryAction: "environment-update",
    });
    expect(resolveGoatMcpToolPresentation(rawName)).toEqual({
      displayName: "Run code mode",
      logo: "t3-code",
    });
  });

  it("resolves goat_call targeting code.run, goat_run, and goat_code_run via resolveGoatMcpItemCall", () => {
    for (const input of [
      { path: "code.run", args: { code: "return 1;" } },
      { path: "goat_run", args: { code: "return 1;" } },
      { path: "goat_code_run", args: { code: "return 1;" } },
      { resource: "code", verb: "run", args: { code: "return 1;" } },
    ]) {
      const resolved = resolveGoatMcpItemCall({
        toolName: "mcp__goat__goat_call",
        input,
      });
      expect(resolved.toolName).toBe("goat_run");
      expect(resolved.input).toEqual({ code: "return 1;" });
      expect(resolved.definition?.labels).toEqual(["Run", "Running", "Ran", "code mode"]);
      expect(resolved.presentation).toEqual({ displayName: "Run code mode", logo: "t3-code" });
    }
  });

  it("resolves direct goat_run calls via resolveGoatMcpItemCall", () => {
    const resolved = resolveGoatMcpItemCall({
      toolName: "mcp__goat__goat_run",
      input: { code: "await goat.project.list()" },
    });
    expect(resolved.toolName).toBe("mcp__goat__goat_run");
    expect(resolved.input).toEqual({ code: "await goat.project.list()" });
    expect(resolved.definition?.labels).toEqual(["Run", "Running", "Ran", "code mode"]);
    expect(resolved.presentation).toEqual({ displayName: "Run code mode", logo: "t3-code" });
  });

  it("keeps goat_screen_run as screen code and never matches goat_run", () => {
    for (const screenName of [
      "goat_screen_run",
      "mcp__goat__goat_screen_run",
      "mcp_goat_goat_screen_run",
      "goat__goat_screen_run",
    ]) {
      expect(resolveGoatMcpToolId(screenName)).toBe("goat_screen_run");
      expect(resolveGoatMcpShippedToolId(screenName)).toBe("goat_screen_run");
      expect(resolveGoatMcpToolDefinition(screenName)?.labels).toEqual([
        "Run",
        "Running",
        "Ran",
        "screen code",
      ]);
      expect(resolveGoatMcpToolPresentation(screenName)).toEqual({
        displayName: "Run screen code",
        logo: "t3-code",
      });
    }
  });

  it("rejects non-GOAT MCP servers and unknown tool names", () => {
    expect(resolveGoatMcpToolId("mcp__other__goat_run")).toBeNull();
    expect(resolveGoatMcpShippedToolId("mcp__other__goat_run")).toBeNull();
    expect(resolveGoatMcpToolDefinition("mcp__other__goat_run")).toBeNull();
    expect(resolveGoatMcpToolId("unknown_tool")).toBeNull();
    expect(resolveGoatMcpToolId(null)).toBeNull();
    expect(resolveGoatMcpToolId(undefined)).toBeNull();
  });
});
