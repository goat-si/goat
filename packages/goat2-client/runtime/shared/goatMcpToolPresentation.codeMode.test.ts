import { summarizeGoatToolCalls } from "@goat2/client/work-log";
import { describe, expect, it } from "vitest";
import {
  GOAT_MCP_TOOL_NAMES,
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
  resolveGoatMcpToolDefinition,
  resolveGoatMcpToolId,
  resolveGoatMcpToolPresentation,
} from "./goatMcpToolPresentation.ts";

describe("goatMcpToolPresentation Universal Code Mode", () => {
  it("registers goat_run, goat_code_run, and code.run in GOAT_MCP_TOOL_NAMES alongside v1 tools", () => {
    for (const name of ["goat_run", "goat_code_run", "code.run", "goat_screen_run", "goat_call"]) {
      expect(GOAT_MCP_TOOL_NAMES.has(name)).toBe(true);
    }
  });

  const labels = ["Run", "Running", "Ran", "code mode"];
  const presentation = { displayName: "Run code mode", logo: "goat2" };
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
    expect(resolveGoatMcpToolDefinition(rawName)).toEqual({
      displayName: presentation.displayName, labels, icon: "goat2", summaryAction: "code-run",
    });
    expect(resolveGoatMcpToolPresentation(rawName)).toEqual(presentation);
  });

  function checkCall(toolName: string, input: unknown, expectedName: string, code: string) {
    const resolved = resolveGoatMcpItemCall({ toolName, input });
    expect(resolved.toolName).toBe(expectedName);
    expect(resolved.input).toEqual({ code });
    expect(resolved.definition?.labels).toEqual(labels);
    expect(resolved.presentation).toEqual(presentation);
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
      expect(resolveGoatMcpToolDefinition(name)?.labels).toEqual(["Run", "Running", "Ran", "screen code"]);
      expect(resolveGoatMcpToolPresentation(name)).toEqual({ displayName: "Run screen code", logo: "goat2" });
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

describe("summarizeGoatToolCalls", () => {
  it("never says GOAT Bot's notes changed when the request was refused", () => {
    const refused = {
      outcome: "completed" as const,
      input: { kind: "remember", quote: "remember that staging is staging-02" },
      output: { outcome: "refused", reason: "busy", told: true, message: "Not changed." },
    };
    const notes = resolveGoatMcpToolDefinition("goat_channel_notes_change");
    expect(notes?.labels[2]).toBe("Requested");
    expect(summarizeGoatToolCalls(notes!.summaryAction, [refused]).label).toBe(
      "Requested GOAT Bot notes changes 1 time",
    );
  });
});
