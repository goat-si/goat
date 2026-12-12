import { describe, expect, it } from "vitest";
import { tokenizeJsForCookieGuard } from "./evaluateGuardTokenizer.ts";

describe("cookie guard tokenizer string handling", () => {
  it("preserves empty, large, paired and lone surrogate string contents", () => {
    for (const value of ["", "a".repeat(100_000), "😀\ud800"]) {
      expect(tokenizeJsForCookieGuard(`'${value}'`).tokens).toEqual([{ kind: "str", value }]);
    }
  });

  it("folds quoted and template strings while retaining escapes", () => {
    expect(tokenizeJsForCookieGuard(String.raw`'a\x62' + "c\u0064"`).tokens).toEqual([
      { kind: "str", value: "abcd" },
    ]);
    expect(tokenizeJsForCookieGuard('`a${"b"}c`').tokens).toEqual([
      { kind: "str", value: "abc" },
    ]);
    expect(tokenizeJsForCookieGuard(String.raw`'a\'b'`).tokens).toEqual([
      { kind: "str", value: String.raw`a\'b` },
    ]);
    expect(tokenizeJsForCookieGuard(String.raw`cook\u0069e`).tokens).toEqual([
      { kind: "ident", value: "cookie" },
    ]);
  });
});
