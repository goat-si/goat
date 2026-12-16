import { expect, it } from "vitest";
import {
  normalizeDisplay,
  joinSegments,
  heardPrefix,
  tailForPill,
  detectLang,
  paragraphBreaks,
} from "./normalize.ts";

it("normalizes N1–N6 only on display copies", () => {
  for (const [raw, expected] of [
    ["오늘\n배포\t 전에", "오늘 배포 전에"],
    ["네 , 맞아요 .", "네, 맞아요."],
    ["( 예: main )", "(예: main)"],
    ["됐어요.다음은", "됐어요. 다음은"],
    ["v2.1 3.5초 index.ts goat.ai", "v2.1 3.5초 index.ts goat.ai"],
    ["정말?? 네?! …", "정말? 네?!…"],
    ["U.S.A. https://example.org/A.B", "U.S.A. https://example.org/A.B"],
  ] as const) {
    expect(normalizeDisplay(raw)).toBe(expected);
    expect(normalizeDisplay(expected)).toBe(expected);
  }
});
it("uses J1–J3 only between phrases", () => {
  for (const [a, b, want] of [
    ["Hi", ", there", "Hi, there"],
    ["(", "main", "(main"],
    ["PR", "을 확인해", "PR을 확인해"],
    ["GOAT", "에서 PR", "GOAT에서 PR"],
    ["다음", "이제", "다음 이제"],
    ["3", "입니다", "3입니다"],
  ] as const)
    expect(joinSegments(a, b)).toBe(want);
});
it("never cuts a grapheme, number, URL or abbreviation", () => {
  for (const glyph of ["👩‍💻", "한", "á", "🇰🇷"]) {
    for (let i = 1; i < glyph.length; i++)
      expect(heardPrefix("a " + glyph + " end", 2 + i)).toBe("a");
    expect(tailForPill("a " + glyph + " end", 5)).toBe("end");
  }
  expect(heardPrefix("a    b c", 5)).toBe("a");
  expect(paragraphBreaks("a".repeat(420) + " U.S. next 2.3 https://a.b/c now")).toEqual([]);
  expect(["가", "abc", "中文 a"].map(detectLang)).toEqual(["ko", "en", "und"]);
});
