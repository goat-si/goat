import { describe, expect, it } from "vitest";
import { classifyTerminalPaste, LARGE_PASTE_BYTES, sanitizeTerminalPaste } from "./terminalPasteHazard.ts";
import { terminalPastePreview } from "./terminalPastePreview.ts";

const shown = (text: string) => terminalPastePreview(text).parts.map((part) => part.text).join("");
const hazards = (text: string, bracketed = true) => classifyTerminalPaste(text, bracketed).hazards;

describe("classifyTerminalPaste", () => {
  it.each(["ls -la", "한글 이름 🚀", "a\tb", "", "x".repeat(LARGE_PASTE_BYTES - 1)])("lets a clean paste through (%#)", (text) => {
    expect(classifyTerminalPaste(text, false)).toMatchObject({ hazardous: false, hazards: [], canSanitize: false });
  });

  it("lets several lines through while the program takes bracketed pastes", () => {
    expect(hazards("one\ntwo\r\nthree")).toEqual([]);
  });

  it("finds NUL bytes", () => {
    expect(hazards("ls\0-la")).toEqual(["nul_byte"]);
  });

  it.each(["\x1b[201~", "\x1b[200~", "\x9b201~", "\x9b200~"])("finds a bracketed paste mark (%#)", (mark) => {
    expect(hazards("safe" + mark + "rm -rf ~")).toEqual(["bracketed_paste_escape", "dangerous_control"]);
  });

  it.each(["\x03", "\x08", "\x0b", "\x0c", "\x1b", "\x7f", "\x80", "\x9f"])("finds a control character (%#)", (control) => {
    expect(hazards("a" + control + "b")).toEqual(["dangerous_control"]);
  });

  it.each(["one\ntwo", "ls\n", "ls\r", "a\r\nb"])("finds line breaks a program without bracketed paste would run (%#)", (text) => {
    expect(hazards(text, false)).toEqual(["multiline_unbracketed"]);
  });

  it("counts the size in UTF-8 bytes", () => {
    expect(hazards("가".repeat(5_461))).toEqual([]);
    expect(hazards("가".repeat(5_462))).toEqual(["large_payload"]);
    expect(classifyTerminalPaste("가".repeat(5_462), true).byteLength).toBe(16_386);
  });

  it("shows every control character in the preview", () => {
    const report = classifyTerminalPaste("a\0b\x1b[201~c\x1b[31m\x7f\x85\nd\te", true);
    expect(terminalPastePreview(report.text).parts.filter((part) => part.control).map((part) => part.text)).toEqual(["\u2400", "<ESC[201~>", "\u241b", "\u2421", "<0x85>", "\u21b5"]);
    expect(shown(report.text)).toBe("a\u2400b<ESC[201~>c\u241b[31m\u2421<0x85>\u21b5\nd\te");
    expect(report).toMatchObject({ lineCount: 2 });
    expect(terminalPastePreview(report.text).truncated).toBe(false);
  });

  it("bounds the preview by characters and by lines", () => {
    const long = terminalPastePreview("x".repeat(511) + "🚀" + "y".repeat(LARGE_PASTE_BYTES));
    expect(long.parts).toEqual([{ text: "x".repeat(511), control: false }]);
    expect(long.truncated).toBe(true);
    const tall = "l\n".repeat(40);
    expect(shown(tall).split("\n")).toHaveLength(12);
    expect(terminalPastePreview(tall).truncated).toBe(true);
    expect(classifyTerminalPaste(tall, false).lineCount).toBe(41);
  });

  it("offers to strip only when that leaves a safe paste", () => {
    expect(classifyTerminalPaste("ls\0", true).canSanitize).toBe(true);
    expect(classifyTerminalPaste("\x1b[31mred\x1b[0m " + "x".repeat(LARGE_PASTE_BYTES), true).canSanitize).toBe(true);
    // Two lines without bracketed paste still run one by one.
    expect(classifyTerminalPaste("a\0\nb", false).canSanitize).toBe(false);
    expect(classifyTerminalPaste("\0\0", true).canSanitize).toBe(false);
    expect(classifyTerminalPaste("a\nb", false).canSanitize).toBe(false);
  });
});

describe("sanitizeTerminalPaste", () => {
  it("removes marks, escape sequences and controls and keeps tabs and line breaks", () => {
    expect(sanitizeTerminalPaste("a\0\tb\x1b[201~\n\x1b[31mred\x1b[0m\x07\x85")).toBe("a\tb\nred");
  });

  it("leaves no mark that removing another one would create", () => {
    expect(sanitizeTerminalPaste("x\x1b[2\x1b[201~01~y")).not.toMatch(/\x1b|20[01]~/);
  });
});
