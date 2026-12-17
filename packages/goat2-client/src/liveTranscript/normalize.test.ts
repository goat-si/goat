import { expect, it } from "vitest";
import {
  normalizeDisplay,
  joinSegments,
  heardPrefix,
  tailForPill,
  detectLang,
  paragraphBreaks,
} from "./normalize.ts";
import { isSilencePhantom, collapseRepeats } from "./phantom.ts";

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

it("recognizes only whole silence phantoms, never real short replies", () => {
  for (const phantom of ["시청해 주셔서 감사합니다.", "구독과 좋아요 부탁드립니다!", "MBC 뉴스 이덕영입니다.", "Thanks for watching!", "Subtitles by the Amara.org community", "♪♪", "[Music]", "(박수)"])
    expect(isSilencePhantom(phantom), phantom).toBe(true);
  for (const real of ["감사합니다", "네", "thank you", "Thanks!", "자막", "음악", "music", "MBC 뉴스 관련 질문입니다", "please open amara.org now", "...", "이 영상 시청해 주셔서 감사합니다 라고 끝에 넣어줘", "subscribe 버튼 어디 있어?", ""])
    expect(isSilencePhantom(real), real).toBe(false);
});

it("collapses a speech model's repetition loop but keeps doubled words", () => {
  expect(collapseRepeats("안녕하세요 안녕하세요 안녕하세요 안녕하세요")).toBe("안녕하세요");
  expect(collapseRepeats("I think so I think so I think so.")).toBe("I think so.");
  expect(collapseRepeats("감사합니다감사합니다감사합니다")).toBe("감사합니다");
  expect(collapseRepeats("네 네 알겠어요")).toBe("네 네 알겠어요");
  expect(collapseRepeats("PR 올려줘 그리고 리뷰 요청해줘")).toBe("PR 올려줘 그리고 리뷰 요청해줘");
  // Digits repeat on purpose; short emphasis is speech.
  for (const kept of ["예산은 1000000원", "123123123", "100 100 100", "７ ７ ７", "그래그래그래", "하하하하하하"]) expect(collapseRepeats(kept)).toBe(kept);
});
