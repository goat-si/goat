// threadSearchOccurrences.ts: GOAT 1's cases (packages/shared/src/threadSearch.test.ts, as counts), more folding
// edges, and a seeded parity sweep against GOAT 1's countThreadSearchOccurrences.
import * as v1 from "@goat2/client/thread-search";
import { describe, expect, it } from "vitest";
import { countThreadSearchOccurrences } from "./threadSearchOccurrences";

describe("countThreadSearchOccurrences", () => {
  it("keeps offsets through large text and unmatched surrogate code units", () => {
    expect(countThreadSearchOccurrences("", "İ")).toBe(0);
    expect(countThreadSearchOccurrences("İ😀\ud800".repeat(25_000), "i😀\ud800")).toBe(25_000);
  });
  it.each([
    ["Deploy the Deployment", "deploy", 2],
    ["aaaa", "aa", 2],
    ["İİİ needle", "needle", 1],
    ["ΟΣ ος οσ", "Σ", 3],
    ["ΟΣ ος οσ", "ς", 3],
    ["İ ΟΣ", "Σ", 1],
    ["don't don’t", "don’t", 2],
    ["İ don‘t", "don't", 1],
    ["📍 İstanbul ıstanbul i\u0307stanbul", "istanbul", 1],
    ["Istanbul istanbul", "İSTANBUL", 2],
  ])("counts %j in %j (GOAT 1 case)", (text, query, expected) => {
    expect(countThreadSearchOccurrences(text, query)).toBe(expected);
  });

  it.each([
    ["", "a", 0],
    ["abc", "", 0],
    ["", "", 0],
    ["ab", "abc", 0],
    ["aaa", "aaa", 1],
    ["aaaaa", "aa", 2],
    ["ABC abc AbC", "aBc", 3],
    ["straße STRASSE", "straße", 1],
    ["ﬁle file", "file", 1],
    ["🙂🙂🙂", "🙂", 3],
    ["‘quoted’", "'quoted'", 1],
    ["'quoted'", "‘quoted’", 1],
    ["ıi", "I", 1],
  ])("counts %j in %j", (text, query, expected) => {
    expect(countThreadSearchOccurrences(text, query)).toBe(expected);
  });
});

describe("parity with GOAT 1", () => {
  const alphabet = ["a", "A", "b", "i", "I", "İ", "ı", "σ", "Σ", "ς", "'", "‘", "’", "ß", "ﬁ", "🙂", " ", "i\u0307", "Ω", "ǅ"];

  function seeded(seed: number) {
    let state = seed >>> 0;
    return () => {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      return state / 2 ** 32;
    };
  }

  it("matches over 4,000 seeded text and query pairs", () => {
    const random = seeded(7);
    const pick = (length: number) => Array.from({ length }, () => alphabet[Math.floor(random() * alphabet.length)]).join("");
    let compared = 0;
    let nonZero = 0;
    for (let index = 0; index < 4000; index += 1) {
      const text = pick(Math.floor(random() * 24));
      const query = pick(Math.floor(random() * 4));
      const expected = v1.countThreadSearchOccurrences(text, query);
      expect(countThreadSearchOccurrences(text, query), JSON.stringify([text, query])).toBe(expected);
      compared += 1;
      if (expected > 0) nonZero += 1;
    }
    expect(compared).toBe(4000);
    expect(nonZero).toBeGreaterThan(500);
  });
});
