import { describe, expect, it } from "vite-plus/test";

import {
  chunkTerminalWrite,
  encodeBracketedTerminalPaste,
  encodeTerminalPaste,
  resolveModifiedTerminalInput,
  TERMINAL_NAVIGATION_KEYS,
  TERMINAL_SHIFT_KEYS,
  TERMINAL_WRITE_MAX_LENGTH,
} from "./terminalInput";

const byte = (code: number) => String.fromCharCode(code);
const ESC = byte(0x1b);
const CTRL_V = byte(0x16);

describe("resolveModifiedTerminalInput", () => {
  it("offers Home, End, Page Up and Page Down as xterm sequences", () => {
    expect(TERMINAL_NAVIGATION_KEYS.map(({ key, label, data }) => [key, label, data])).toEqual([
      ["home", "home", `${ESC}[H`],
      ["end", "end", `${ESC}[F`],
      ["pgup", "pgup", `${ESC}[5~`],
      ["pgdn", "pgdn", `${ESC}[6~`],
    ]);
  });

  it("offers Shift+Tab (CSI Z) and Shift+Left (CSI 1;2D) quick-key sequences", () => {
    expect(TERMINAL_SHIFT_KEYS.map(({ key, label, data }) => [key, label, data])).toEqual([
      ["shift-tab", "⇧tab", `${ESC}[Z`],
      ["shift-left", "⇧←", `${ESC}[1;2D`],
    ]);
  });

  it.each([
    ["H", "ctrl", `${ESC}[1;5H`],
    ["F", "ctrl", `${ESC}[1;5F`],
    ["H", "meta", `${ESC}[1;3H`],
    ["F", "meta", `${ESC}[1;3F`],
  ] as const)("encodes %s (Home/End) with the %s cursor modifier", (final, modifier, data) => {
    expect(
      resolveModifiedTerminalInput({ data: `${ESC}[${final}`, modifier, hostPlatform: "linux" }),
    ).toEqual({ kind: "write", data });
  });

  it.each([
    ["5", "ctrl", `${ESC}[5;5~`],
    ["6", "ctrl", `${ESC}[6;5~`],
    ["5", "meta", `${ESC}[5;3~`],
    ["6", "meta", `${ESC}[6;3~`],
  ] as const)("encodes Page key %s with the %s modifier parameter", (code, modifier, data) => {
    expect(
      resolveModifiedTerminalInput({ data: `${ESC}[${code}~`, modifier, hostPlatform: "linux" }),
    ).toEqual({ kind: "write", data });
  });

  it.each(["A", "B", "C", "D", "H", "F"])(
    "turns application-mode (SS3) %s into the modified CSI form for Alt and Ctrl",
    (final) => {
      expect(
        resolveModifiedTerminalInput({ data: `${ESC}O${final}`, modifier: "meta", hostPlatform: "linux" }),
      ).toEqual({ kind: "write", data: `${ESC}[1;3${final}` });
      expect(
        resolveModifiedTerminalInput({ data: `${ESC}O${final}`, modifier: "ctrl", hostPlatform: "linux" }),
      ).toEqual({ kind: "write", data: `${ESC}[1;5${final}` });
    },
  );

  it.each(["A", "B", "C", "D"])("encodes ctrl+arrow %s with the cursor modifier", (arrow) => {
    expect(
      resolveModifiedTerminalInput({
        data: `${ESC}[${arrow}`,
        modifier: "ctrl",
        hostPlatform: "linux",
      }),
    ).toEqual({ kind: "write", data: `${ESC}[1;5${arrow}` });
  });

  it.each(["A", "B", "C", "D"])("encodes meta+arrow %s with the cursor modifier", (arrow) => {
    expect(
      resolveModifiedTerminalInput({
        data: `${ESC}[${arrow}`,
        modifier: "meta",
        hostPlatform: "linux",
      }),
    ).toEqual({ kind: "write", data: `${ESC}[1;3${arrow}` });
  });

  it.each(["a", "", ESC, `${ESC}[1;5D`, `${ESC}[D\n`, `${ESC}[3~`, `${ESC}OP`])(
    "preserves non-arrow modifier handling for %j",
    (data) => {
      expect(
        resolveModifiedTerminalInput({ data, modifier: "meta", hostPlatform: "linux" }),
      ).toEqual({
        kind: "write",
        data: `${ESC}${data}`,
      });
    },
  );

  it("pastes on ctrl+v for windows, linux, and unknown hosts", () => {
    for (const hostPlatform of ["windows", "linux", "unknown"] as const) {
      expect(resolveModifiedTerminalInput({ data: "v", modifier: "ctrl", hostPlatform })).toEqual({
        kind: "paste",
      });
      expect(resolveModifiedTerminalInput({ data: "V", modifier: "ctrl", hostPlatform })).toEqual({
        kind: "paste",
      });
    }
  });

  it("pastes on cmd+v and forwards raw ctrl+v on mac hosts", () => {
    expect(
      resolveModifiedTerminalInput({ data: "v", modifier: "meta", hostPlatform: "mac" }),
    ).toEqual({ kind: "paste" });
    expect(
      resolveModifiedTerminalInput({ data: "v", modifier: "ctrl", hostPlatform: "mac" }),
    ).toEqual({ kind: "write", data: CTRL_V });
  });
});

describe("encodeTerminalPaste", () => {
  it("turns LF and CRLF line breaks into a single carriage return each", () => {
    expect(encodeTerminalPaste("one\ntwo\r\nthree\n")).toBe("one\rtwo\rthree\r");
  });

  it("replaces unsafe control bytes with spaces but keeps tabs", () => {
    expect(encodeTerminalPaste(`a${byte(0)}b${ESC}c${byte(0x7f)}d\te`)).toBe("a b c d\te");
  });

  it("never lets a bracketed-paste end marker reach the shell", () => {
    expect(encodeTerminalPaste(`safe${ESC}[201~; rm -rf /\n`)).toBe("safe [201~; rm -rf /\r");
  });
});

describe("encodeBracketedTerminalPaste", () => {
  it("wraps Korean and multi-line text in bracketed paste markers with optional CR", () => {
    expect(encodeBracketedTerminalPaste("안녕하세요\n두 번째 줄", { sendEnter: true })).toBe(
      `${ESC}[200~안녕하세요\r두 번째 줄${ESC}[201~\r`,
    );
    expect(encodeBracketedTerminalPaste("echo hi", { sendEnter: false })).toBe(
      `${ESC}[200~echo hi${ESC}[201~`,
    );
  });

  it("strips embedded bracketed paste markers and unsafe controls while keeping tabs", () => {
    expect(
      encodeBracketedTerminalPaste(`ok${ESC}[201~bad${ESC}[200~\tline\r\nnext`, {
        sendEnter: false,
      }),
    ).toBe(`${ESC}[200~okbad\tline\rnext${ESC}[201~`);
  });

  it("returns empty string for empty input", () => {
    expect(encodeBracketedTerminalPaste("", { sendEnter: true })).toBe("");
  });
});

describe("chunkTerminalWrite", () => {
  it("splits oversized writes so every chunk fits the contract", () => {
    const chunks = chunkTerminalWrite("y".repeat(TERMINAL_WRITE_MAX_LENGTH * 2 + 5));
    expect(chunks.map((chunk) => chunk.length)).toEqual([
      TERMINAL_WRITE_MAX_LENGTH,
      TERMINAL_WRITE_MAX_LENGTH,
      5,
    ]);
    expect(chunks.join("")).toHaveLength(TERMINAL_WRITE_MAX_LENGTH * 2 + 5);
  });

  it("does not cut a surrogate pair in half at the boundary", () => {
    const data = `${"z".repeat(TERMINAL_WRITE_MAX_LENGTH - 1)}😀tail`;
    const chunks = chunkTerminalWrite(data);
    expect(chunks[0]).toHaveLength(TERMINAL_WRITE_MAX_LENGTH - 1);
    expect(chunks[1]).toBe("😀tail");
    expect(chunks.join("")).toBe(data);
  });
});
