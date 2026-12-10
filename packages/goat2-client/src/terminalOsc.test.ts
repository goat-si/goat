import { describe, expect, it } from "vitest";
import { createOscScanner, parseOsc7Uri, sanitizeOscTitle, stripAnsi } from "./terminalOsc.ts";

describe("createOscScanner", () => {
  it("reports OSC 7 cwd, OSC 0/2 titles and OSC 133 command marks, with BEL or ST terminators", () => {
    const scanner = createOscScanner();
    const events = scanner.scan("a\x1b]7;file://box/home/me/src%20x\x07b\x1b]2;vim main.rs\x1b\\\x1b]133;C\x07\x1b]133;D;2\x07");
    expect(events).toEqual([
      { kind: "cwd", host: "box", path: "/home/me/src x" },
      { kind: "title", text: "vim main.rs" },
      { kind: "command", phase: "start", exitCode: null },
      { kind: "command", phase: "done", exitCode: 2 },
    ]);
  });

  it("joins a sequence split across chunks", () => {
    const scanner = createOscScanner();
    expect(scanner.scan("out\x1b]7;file://bo")).toEqual([]);
    expect(scanner.scan("x/tmp\x1b")).toEqual([]);
    expect(scanner.scan("\\more")).toEqual([{ kind: "cwd", host: "box", path: "/tmp" }]);
  });

  it("reports OSC 9, 777 notify and 99 as notifications but OSC 9;4 as progress only", () => {
    const scanner = createOscScanner();
    expect(scanner.scan("\x1b]9;4;1;50\x07\x1b]9;Build done\x07\x1b]777;notify;CI;green\x07\x1b]99;i=1:p=body;Tests passed\x07")).toEqual([
      { kind: "progress" },
      { kind: "notify", source: "osc9", title: "", body: "Build done" },
      { kind: "notify", source: "osc777", title: "CI", body: "green" },
      { kind: "notify", source: "osc99", title: "", body: "Tests passed" },
    ]);
  });

  it("drops an unterminated sequence that grows past the cap and keeps scanning", () => {
    const scanner = createOscScanner();
    expect(scanner.scan("\x1b]2;" + "x".repeat(5000))).toEqual([]);
    expect(scanner.scan("\x07\x1b]2;ok\x07")).toEqual([{ kind: "title", text: "ok" }]);
  });

  it("forgets a half-read sequence on reset (a history replay starts clean)", () => {
    const scanner = createOscScanner();
    scanner.scan("\x1b]2;half");
    scanner.reset();
    expect(scanner.scan("tail\x07")).toEqual([]);
  });
});

describe("parseOsc7Uri", () => {
  it("accepts file:// and kitty-shell-cwd:// with an absolute path, and refuses anything else", () => {
    expect(parseOsc7Uri("file:///Users/me")).toEqual({ host: "", path: "/Users/me" });
    expect(parseOsc7Uri("kitty-shell-cwd://mac/Users/me")).toEqual({ host: "mac", path: "/Users/me" });
    expect(parseOsc7Uri("file://pc/C:/work")).toEqual({ host: "pc", path: "C:/work" });
    expect(parseOsc7Uri("http://x/y")).toBeNull();
    expect(parseOsc7Uri("file://host")).toBeNull();
    expect(parseOsc7Uri("file://host/%E0%A4%A")).toBeNull();
  });
});

describe("stripAnsi", () => {
  it("removes CSI, OSC and other escapes, applies carriage returns and backspaces", () => {
    expect(stripAnsi("\x1b[1;31mred\x1b[0m \x1b]8;;http://x\x07link\x1b]8;;\x07")).toBe("red link");
    expect(stripAnsi("10%\r50%\r100%\r\ndone")).toBe("100%\ndone");
    expect(stripAnsi("abx\bc\x00")).toBe("abc");
  });
});

describe("sanitizeOscTitle", () => {
  it("keeps one trimmed line of at most 128 characters, null when blank", () => {
    expect(sanitizeOscTitle("  \x1b[1mvim\x1b[0m\n main  ")).toBe("vim main");
    expect(sanitizeOscTitle("\x07 \t")).toBeNull();
    expect(sanitizeOscTitle("x".repeat(300))?.length).toBe(128);
  });
});
