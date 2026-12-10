import { describe, expect, it } from "vitest";
import { terminalChatInsert } from "./terminalChatInsert.ts";

const options = {
  source: { label: "zsh · repo", machineName: "This machine", cwd: "/r" },
  targetMachineName: "This machine",
  header: (source: string) => "Terminal context (" + source + "):",
  omissionLine: (count: number) => "[... " + count + " lines omitted ...]",
};

describe("terminalChatInsert", () => {
  it("fences the stripped text under its header, longer than any backtick run inside", () => {
    const insert = terminalChatInsert("\x1b[1mrun ```x```\x1b[0m\n", options);
    expect(insert?.text).toBe("Terminal context (zsh · repo (/r)):\n````\nrun ```x```\n````\n");
  });

  it("is null for blank output", () => {
    expect(terminalChatInsert("\x1b[2J\r\n  \n", options)).toBeNull();
  });

  it("caps a long selection", () => {
    const insert = terminalChatInsert(Array.from({ length: 500 }, (_, i) => String(i)).join("\n"), options);
    expect(insert?.chip.truncated).toBe(true);
    expect(insert?.text).toContain("lines omitted");
  });
});
