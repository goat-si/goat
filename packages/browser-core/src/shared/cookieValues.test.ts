import { describe, expect, it } from "vitest";
import { redactCookieValues } from "./cookieValues.ts";

describe("redacting multiple spans", () => {
  it("preserves text between spans including surrogate code units", () => {
    const text = `😀\ud800${"a".repeat(100_000)}tail`;
    expect(redactCookieValues(text, [], [[0, 2, "X"], [3, text.length - 4, "Y"]])).toBe("X\ud800Ytail");
    expect(redactCookieValues("", [])).toBe("");
  });
});
