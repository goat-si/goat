// projectScriptInput.ts against GOAT 1's projectScriptTerminalInput (packages/v1/shared/src/projectScripts.ts).
import * as v1 from "@goat/shared/projectScripts";
import { describe, expect, it } from "vitest";
import { projectScriptTerminalInput } from "./projectScriptInput";

describe("projectScriptTerminalInput", () => {
  it("prefixes one space and ends with a carriage return", () => {
    expect(projectScriptTerminalInput("pnpm dev")).toBe(" pnpm dev\r");
    expect(projectScriptTerminalInput("")).toBe(" \r");
    expect(projectScriptTerminalInput("a\nb")).toBe(" a\nb\r");
  });

  it.each(["pnpm dev", "", " already spaced", "echo $HOME && ls\n", "line1\r\nline2", "한글 ✓"])("matches GOAT 1 for %j", (command) => {
    expect(projectScriptTerminalInput(command)).toBe(v1.projectScriptTerminalInput(command));
  });
});
