import { describe, expect, it } from "vitest";
import { insertRankedSearchResult, scoreQueryMatch, scoreSubsequenceMatch } from "./searchRanking.ts";

function expectBetter(first: number | null, second: number | null) {
  expect(first).not.toBeNull();
  expect(second).not.toBeNull();
  expect(first!).toBeLessThan(second!);
}

describe("scoreQueryMatch", () => {
  it("treats boundary matches as stronger than generic contains matches", () => {
    const score = (value: string) => scoreQueryMatch({
      value, query: "fix", exactBase: 0, prefixBase: 10, boundaryBase: 20, includesBase: 30, boundaryMarkers: ["-"],
    });
    expectBetter(score("gh-fix-ci"), score("highfixci"));
  });
});

describe("scoreSubsequenceMatch", () => {
  it("scores tighter subsequences ahead of looser ones", () => {
    expectBetter(scoreSubsequenceMatch("ghfixci", "gfc"), scoreSubsequenceMatch("github-fix-ci", "gfc"));
  });
});

describe("insertRankedSearchResult", () => {
  it("keeps the best-ranked candidates within the limit", () => {
    const candidate = (item: string, score: number) => ({ item, score, tieBreaker: item });
    const ranked = [candidate("b", 20), candidate("d", 40)];
    insertRankedSearchResult(ranked, candidate("a", 10), 2);
    insertRankedSearchResult(ranked, candidate("c", 30), 2);
    expect(ranked.map((entry) => entry.item)).toEqual(["a", "b"]);
  });
});
