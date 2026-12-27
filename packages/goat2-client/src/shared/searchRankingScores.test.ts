import { describe, expect, it } from "vitest";
import { normalizeSearchQuery, scoreQueryMatch } from "./searchRanking.ts";

const ALL_TIERS = { exactBase: 0, prefixBase: 100, boundaryBase: 200, includesBase: 300, fuzzyBase: 400 } as const;

describe("scoreQueryMatch", () => {
  it("treats boundary matches as stronger than generic contains matches", () => {
    const tiers = { exactBase: 0, prefixBase: 10, boundaryBase: 20, includesBase: 30, boundaryMarkers: ["-"] };
    const boundaryScore = scoreQueryMatch({ ...tiers, value: "gh-fix-ci", query: "fix" });
    const containsScore = scoreQueryMatch({ ...tiers, value: "highfixci", query: "fix" });
    expect(boundaryScore).toBe(20 + 3 * 2 + 6);
    expect(containsScore).toBe(30 + 4 * 2 + 6);
  });

  it("scores tighter subsequences ahead of looser ones", () => {
    const compact = scoreQueryMatch({ value: "ghfixci", query: "gfc", exactBase: 0, fuzzyBase: 0 });
    const spread = scoreQueryMatch({ value: "github-fix-ci", query: "gfc", exactBase: 0, fuzzyBase: 0 });
    // compact: first 0, gaps 1+2, span 3, length 4; spread: first 0, gaps 6+3, span 9, length 10.
    expect(compact).toBe(0 + 3 * 3 + 3 + 4);
    expect(spread).toBe(0 + 9 * 3 + 9 + 10);
  });

  it("returns each tier's base plus its position and length penalties", () => {
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "src", query: "src" })).toBe(0);
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "source", query: "sou" })).toBe(100 + 3);
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "my_source", query: "sou" })).toBe(200 + 3 * 2 + 6);
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "resource", query: "sou" })).toBe(300 + 2 * 2 + 5);
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "s-o-u", query: "sou" })).toBe(400 + 0 + 2 * 3 + 2 + 2);
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "abc", query: "xyz" })).toBeNull();
  });

  it("takes the earliest boundary across markers and the default markers when none are given", () => {
    expect(scoreQueryMatch({ exactBase: 0, boundaryBase: 0, value: "a/b c/d-fix_fix", query: "fix" })).toBe(
      8 * 2 + 12,
    );
    expect(scoreQueryMatch({ exactBase: 0, boundaryBase: 0, value: "a.fix", query: "fix" })).toBeNull();
    expect(
      scoreQueryMatch({ exactBase: 0, boundaryBase: 0, value: "a.fix", query: "fix", boundaryMarkers: ["."] }),
    ).toBe(2 * 2 + 2);
  });

  it("drops position and length penalties when ignorePosition is set", () => {
    const base = { ...ALL_TIERS, ignorePosition: true };
    expect(scoreQueryMatch({ ...base, value: "source", query: "sou" })).toBe(100);
    expect(scoreQueryMatch({ ...base, value: "my_source", query: "sou" })).toBe(200);
    expect(scoreQueryMatch({ ...base, value: "resource", query: "sou" })).toBe(300);
    expect(scoreQueryMatch({ ...base, value: "xx-s-o-u", query: "sou" })).toBe(400 + 2 * 3 + 2);
  });

  it("caps the length penalty at 64 and skips tiers whose base is missing", () => {
    const long = `fix${"x".repeat(200)}`;
    expect(scoreQueryMatch({ exactBase: 0, prefixBase: 0, value: long, query: "fix" })).toBe(64);
    expect(scoreQueryMatch({ exactBase: 0, value: "fixed", query: "fix" })).toBeNull();
    expect(scoreQueryMatch({ exactBase: 0, includesBase: 7, value: "fixed", query: "fix" })).toBe(7 + 2);
  });

  it("returns null for an empty value or query, even when both are empty", () => {
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "", query: "a" })).toBeNull();
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "a", query: "" })).toBeNull();
    expect(scoreQueryMatch({ ...ALL_TIERS, value: "", query: "" })).toBeNull();
  });
});

describe("normalizeSearchQuery", () => {
  it("trims, lowercases and strips the leading pattern after trimming", () => {
    expect(normalizeSearchQuery("  Fix CI  ")).toBe("fix ci");
    expect(normalizeSearchQuery("   ")).toBe("");
    expect(normalizeSearchQuery("")).toBe("");
    expect(normalizeSearchQuery("  //Review", { trimLeadingPattern: /^\/+/ })).toBe("review");
    expect(normalizeSearchQuery("$€Skill", { trimLeadingPattern: /^\p{Sc}+/u })).toBe("skill");
    expect(normalizeSearchQuery("/", { trimLeadingPattern: /^\/+/ })).toBe("");
  });
});
