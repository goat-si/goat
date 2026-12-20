import { describe, expect, it } from "vite-plus/test";
import { seededTextCases } from "../../lib/linearRegexTestSupport";
import { compactDurationLabel, hasSecretValue, removeStackFrame } from "./screenCellText";

const ORIGINAL_SECRET =
  /(?:bearer\s+[A-Za-z0-9._~+/-]{8,}|(?:password|passwd|secret|token|api[_-]?key|authorization|typed[_-]?text|auth[_-]?token|pty[_-]?auth[_-]?token|trace[_-]?auth[_-]?token)\s*[:=]\s*\S+|\b(?:sk-[A-Za-z0-9_-]{10,}|ghp_[A-Za-z0-9]{10,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{12,}|eyJ[A-Za-z0-9_-]{12,}\.[A-Za-z0-9_-]{8,})\b)/iu;
const ORIGINAL_STACK = /\s+at\s+(?:[A-Za-z0-9_$.<>]+\s+\(|\/|[A-Za-z]:\\)/u;
const ORIGINAL_DURATION = /\s+(ms|s)$/u;

describe("linear screen cell text scans", () => {
  it("matches secret detection on all formats, boundaries and seeded inputs", () => {
    const fixed = [
      "", "ordinary title", "Bearer abcdefgh", "bearer\t abcdef._~+/-", "bearer abcdefg",
      "password=value", "passwd: value", "secret\t=\u00a0x", "token=\u2028x", "token= x",
      "api_key:value", "api-key = value", "apikey:value", "authorization: value",
      "typed_text=x", "typed-text=x", "typedtext=x", "auth_token=x", "auth-token=x",
      "pty_auth_token=x", "trace-auth-token=x", "token=   ", "not a token",
      "sk-abcdefghij", "sK-a1_b2-c3d4e5", "sk-abcdefghij--- ", "sk----------a",
      "ask-abcdefghij", "sk-abcdefghij_", "sk-abcdefghijſ", "ſk-abcdefghij", "sK-abcdefghij",
      "ghp_abcdefghij", "ghp_abc-defgh", "xghp_abcdefghij", "ghp_abcdefghij_",
      "xoxb-abcdefghij", "xoxr-a1-b2-c3d4", "xoxz-abcdefghij", "xoxs-abcdefghijſ",
      "AKIAABCDEFGHIJKL", "akiaabcdefghijkl", "AKIAABCDEFGHIJK", "AKIAABCDEFGHIJKL_",
      "AKIAABCDEFGHIJKL", "eyJabcdefghijkl.abcdefgh", "eyJabcdefghijkl.abcdefgh--- ",
      "eyJabcdefghijkl.abcdefg", "eyJabcdefghijkl.abcdefgh_", "xeyJabcdefghijkl.abcdefgh",
    ];
    const seeded = seededTextCases(0x5ec0e7, "Bearer passwordtoken_api-skghpxoAKIAeyJ019_-.:= \t\r\nſK", 600);
    for (const text of [...fixed, ...seeded]) {
      expect(hasSecretValue(text), JSON.stringify(text)).toBe(ORIGINAL_SECRET.test(text));
    }
  });

  it("bounds secret scans on repeated token prefixes and separators", () => {
    for (const text of ["eyJ".repeat(21_667), "token" + " ".repeat(65_000) + "x", "sk-".repeat(21_667)]) {
      const meter = { steps: 0 };
      hasSecretValue(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(80 * text.length + 16);
    }
  });

  it("removes exactly the original first stack-frame fragment", () => {
    const fixed = [
      "", "plain error", "Error at /tmp/file.ts:1", "Error at C:\\work\\file.ts:2",
      "Error at fn (/tmp/file.ts)", "Error at object.method (file.ts)", "Error\t at\r\nfn\u00a0(rest",
      "Error at fn", "Error AT /tmp", "Error at /one at C:\\two", "\u3000at\u2029/absolute",
      "Error at C:/not-windows", "Error at $fn$ <anonymous> (x)", "Error at /",
    ];
    const seeded = seededTextCases(0x57ac9, "atfn obj./\\():CZ09_$.<> \t\r\n\u00a0", 500);
    for (const text of [...fixed, ...seeded]) {
      expect(removeStackFrame(text), JSON.stringify(text)).toBe(text.replace(ORIGINAL_STACK, ""));
    }
  });

  it("bounds stack-frame scans on long whitespace runs", () => {
    for (const text of [" ".repeat(65_000) + "at x", " at ".repeat(16_250), "\t".repeat(65_000) + "x"]) {
      const meter = { steps: 0 };
      removeStackFrame(text, meter);
      expect(meter.steps).toBeLessThanOrEqual(12 * text.length + 16);
    }
  });

  it("compacts duration labels with the original trailing-unit semantics", () => {
    const fixed = ["", "1s", "1 s", "1  ms", "1 \r\n\tms", "1\u00a0s", "1 ms ", "ms", "1m", "1 s\n"];
    const seeded = seededTextCases(0xd07a, "ms012. \t\r\n\u00a0\u2028", 400);
    for (const text of [...fixed, ...seeded]) {
      expect(compactDurationLabel(text), JSON.stringify(text)).toBe(text.replace(ORIGINAL_DURATION, "$1"));
    }
    const meter = { steps: 0 };
    const hostile = " ".repeat(65_000) + "ms";
    compactDurationLabel(hostile, meter);
    expect(meter.steps).toBeLessThanOrEqual(2 * hostile.length + 16);
  });
});
