import { describe, expect, it } from "vitest";
import {
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
  resolveGoatMcpToolDefinition,
  resolveGoatMcpToolId,
} from "./goatMcpToolPresentation.ts";

describe("goatMcpToolPresentation Universal Code Mode", () => {
  const aliases = (id: string, names: string[]) => names.map((name) => [name, id] as const);
  it.each([
    ...aliases("goat_run", [
      "goat_run", "goat__goat_run", "mcp__goat__goat_run", "mcp_goat_goat_run", "goat.goat_run",
      "goat:goat_run", "goat · goat_run", "goat-thread1_goat_run", "Run mcp_goat_goat_run",
      "Run mcp_goat_goat_run?", "goat_run completed",
    ]),
    ...aliases("goat_code_run", [
      "goat_code_run", "mcp__goat__goat_code_run", "mcp_goat_goat_code_run", "goat__goat_code_run",
    ]),
    ...aliases("code.run", ["code.run", "goat.code.run", "mcp__goat__code.run"]),
  ])("resolves %s as code mode (%s -> shipped goat_run)", (rawName, expectedId) => {
    expect(resolveGoatMcpToolId(rawName)).toBe(expectedId);
    expect(resolveGoatMcpShippedToolId(rawName)).toBe("goat_run");
  });

  function checkCall(toolName: string, input: unknown, expectedName: string, code: string) {
    const resolved = resolveGoatMcpItemCall({ toolName, input });
    expect(resolved.toolName).toBe(expectedName);
    expect(resolved.input).toEqual({ code });
  }
  it("resolves goat_call targeting code.run, goat_run, and goat_code_run via resolveGoatMcpItemCall", () => {
    for (const target of [
      { path: "code.run" }, { path: "goat_run" }, { path: "goat_code_run" }, { resource: "code", verb: "run" },
    ]) {
      checkCall("mcp__goat__goat_call", { ...target, args: { code: "return 1;" } }, "goat_run", "return 1;");
    }
  });
  it("resolves direct goat_run calls via resolveGoatMcpItemCall", () => {
    const name = "mcp__goat__goat_run";
    checkCall(name, { code: "await goat.project.list()" }, name, "await goat.project.list()");
  });
  it("keeps goat_screen_run as screen code and never matches goat_run", () => {
    for (const name of [
      "goat_screen_run", "mcp__goat__goat_screen_run", "mcp_goat_goat_screen_run", "goat__goat_screen_run",
    ]) {
      expect(resolveGoatMcpToolId(name)).toBe("goat_screen_run");
      expect(resolveGoatMcpShippedToolId(name)).toBe("goat_screen_run");
    }
  });
  it("rejects non-GOAT MCP servers and unknown tool names", () => {
    const other = "mcp__other__goat_run";
    expect(resolveGoatMcpToolId(other)).toBeNull();
    expect(resolveGoatMcpShippedToolId(other)).toBeNull();
    expect(resolveGoatMcpToolDefinition(other)).toBeNull();
    for (const name of ["unknown_tool", null, undefined]) expect(resolveGoatMcpToolId(name)).toBeNull();
  });
});
