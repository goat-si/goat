import { describe, expect, it } from "vitest";
import { escapeLiteralPercents } from "./MathTypeset.logic";

describe("escapeLiteralPercents", () => {
  it("preserves comments, escapes, unicode and incomplete verbatim text", () => {
    expect(escapeLiteralPercents("")).toBe("");
    expect(escapeLiteralPercents("😀% x% % comment\n\\% \\verb|x%|")).toBe("😀\\% x\\% % comment\n\\% \\verb|x%|");
    expect(escapeLiteralPercents("x% \\verb|unterminated")).toBe("x% \\verb|unterminated");
    expect(escapeLiteralPercents("a%".repeat(10000))).toBe("a\\%".repeat(10000));
    expect(escapeLiteralPercents("\ud800%")).toBe("\ud800\\%");
  });
});
