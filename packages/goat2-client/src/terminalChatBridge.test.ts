import { describe, expect, it } from "vitest";
import {
  bracketedPaste,
  buildTerminalContextChip,
  lastTerminalLines,
  TERMINAL_CHIP_MAX_BYTES,
  TERMINAL_CHIP_MAX_LINES,
  terminalPasteData,
  utf8Length,
} from "./terminalChatBridge.ts";

const omitted = (n: number) => "[... " + n + " lines omitted ...]";
const source = { label: "zsh · repo", machineName: "studio", cwd: "/Users/me/repo" };

describe("buildTerminalContextChip", () => {
  it("strips ANSI and keeps a short selection whole", () => {
    const chip = buildTerminalContextChip("\x1b[32mok\x1b[0m\r\nline 2\n\n", { source, targetMachineName: "studio", omissionLine: omitted });
    expect(chip).toMatchObject({ text: "ok\nline 2", lines: 2, omittedLines: 0, truncated: false, crossMachine: false, header: "zsh · repo (/Users/me/repo)" });
  });

  it("caps at 200 lines with the head and the tail kept around one omission line", () => {
    const raw = Array.from({ length: 1000 }, (_, i) => "line " + i).join("\n");
    const chip = buildTerminalContextChip(raw, { source, targetMachineName: "studio", omissionLine: omitted });
    const lines = chip.text.split("\n");
    expect(lines.length).toBeLessThanOrEqual(TERMINAL_CHIP_MAX_LINES);
    expect(lines[0]).toBe("line 0");
    expect(lines.at(-1)).toBe("line 999");
    expect(chip.truncated).toBe(true);
    expect(lines).toContain(omitted(chip.omittedLines));
    expect(chip.omittedLines + lines.length - 1).toBe(1000);
  });

  it("caps at 8 KiB of UTF-8 even when the lines are few and long", () => {
    const raw = Array.from({ length: 10 }, (_, i) => i + ":" + "한".repeat(2000)).join("\n");
    const chip = buildTerminalContextChip(raw, { source, targetMachineName: "studio", omissionLine: omitted });
    expect(utf8Length(chip.text)).toBeLessThanOrEqual(TERMINAL_CHIP_MAX_BYTES);
    expect(chip.truncated).toBe(true);
    expect(chip.text.startsWith("0:")).toBe(true);
    expect(chip.text).not.toContain("\uFFFD");
  });

  it("sends only machine and label metadata across machines: never the other machine's path", () => {
    const chip = buildTerminalContextChip("x", { source, targetMachineName: "laptop", omissionLine: omitted });
    expect(chip.crossMachine).toBe(true);
    expect(chip.header).toBe("zsh · repo @ studio");
    expect(chip.header).not.toContain("/Users");
  });
});

describe("lastTerminalLines", () => {
  it("returns the last n non-trailing-blank lines, ANSI-stripped", () => {
    const raw = Array.from({ length: 80 }, (_, i) => "\x1b[31mL" + i + "\x1b[0m").join("\r\n") + "\r\n\r\n";
    const lines = lastTerminalLines(raw, 50).split("\n");
    expect(lines.length).toBe(50);
    expect(lines[0]).toBe("L30");
    expect(lines.at(-1)).toBe("L79");
  });
});

describe("bracketedPaste", () => {
  it("wraps text in one bracket pair and never appends a carriage return", () => {
    expect(bracketedPaste("ls -la\n")).toBe("\x1b[200~ls -la\x1b[201~");
    expect(bracketedPaste("a\r\nb\n\n")).toBe("\x1b[200~a\nb\x1b[201~");
  });

  it("removes an embedded end marker and other escapes so pasted text cannot break out and run", () => {
    const pasted = bracketedPaste("echo hi\x1b[201~\rrm -rf /\x1b[200~");
    expect(pasted.startsWith("\x1b[200~")).toBe(true);
    expect(pasted.endsWith("\x1b[201~")).toBe(true);
    expect(pasted.slice(6, -6)).not.toContain("\x1b");
    expect(pasted.slice(6, -6)).not.toContain("\r");
  });

  it("is empty for blank text", () => {
    expect(bracketedPaste("\n\n")).toBe("");
  });
});

describe("terminalPasteData", () => {
  it("brackets when the program asked for bracketed paste", () => {
    expect(terminalPasteData("make\nmake test\n", true)).toEqual({ ok: true, data: "\x1b[200~make\nmake test\x1b[201~" });
  });

  it("without bracketed paste sends one line bare (no CR) and refuses several lines, which would run one by one", () => {
    expect(terminalPasteData("ls -la\n", false)).toEqual({ ok: true, data: "ls -la" });
    expect(terminalPasteData("a\nb", false)).toEqual({ ok: false, reason: "multiline_unbracketed" });
    expect(terminalPasteData("echo\x1b[201~\rrm -rf /", false)).toEqual({ ok: false, reason: "multiline_unbracketed" });
  });

  it("refuses blank text", () => {
    expect(terminalPasteData(" \n", true)).toEqual({ ok: false, reason: "empty" });
  });
});
