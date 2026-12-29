import { describe, expect, it } from "vitest";
import { projectScriptTerminalInput } from "./projectScriptInput";

describe("projectScriptTerminalInput", () => {
  it("prefixes one space and ends with a carriage return", () => {
    expect(projectScriptTerminalInput("pnpm dev")).toBe(" pnpm dev\r");
    expect(projectScriptTerminalInput("")).toBe(" \r");
    expect(projectScriptTerminalInput("a\nb")).toBe(" a\nb\r");
  });
});
