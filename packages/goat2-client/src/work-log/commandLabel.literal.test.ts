import { describe, expect, it } from "vitest";
import { commandProgramName } from "./commandLabel.ts";

describe("PowerShell call literals", () => {
  it("preserves escaped quotes and large Unicode program names", () => {
    expect(commandProgramName("& ''")).toBeNull();
    expect(commandProgramName("& 'can''t.exe'")).toBe("can't.exe");
    expect(commandProgramName('& "ab`"cd.exe"')).toBe('ab"cd.exe');
    const name = `${"a".repeat(100_000)}😀\ud800.exe`;
    expect(commandProgramName(`& '${name}'`)).toBe(name);
  });
});
