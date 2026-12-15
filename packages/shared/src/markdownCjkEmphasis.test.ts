import { describe, expect, it } from "vite-plus/test";
import {
  commonMarkCjkEmphasisEdits,
  markdownWithCommonMarkCjkEmphasis,
} from "./markdownCjkEmphasis.ts";

describe("CommonMark CJK emphasis", () => {
  it("preserves text around multiple repaired spans", () => {
    expect(markdownWithCommonMarkCjkEmphasis("")).toBe("");
    const prefix = `${"x".repeat(100_000)}😀\ud800 `;
    expect(markdownWithCommonMarkCjkEmphasis(`${prefix}**한글(강조)**입니다`)).toBe(
      `${prefix}**한글(강조)\u2060**입니다`,
    );
  });
});

it.each([
  "`**not bold(#1)**까지`",
  "``a ` __（설명）__는 ` b``",
  "```md\n**(설명)**까지\n```",
  "~~~md\n\n~~취소(1)~~도\n~~~",
  "    **(설명)**까지",
  "<div>\n**(설명)**까지\n</div>",
  '<span title="가__(설명)__는">내용</span>',
  "<https://example.com/a_b_(c)**까지>",
  "[문서](https://example.com/a_b_(c)**까지)",
  "https://example.com/foo_한(예)_까지",
  "$가__(설명)__는$",
  "$$\n**(설명)**까지\n$$",
  "\\*\\*not bold(1)\\*\\*까지 \\_예(1)\\_를 \\~\\~한(1)\\~\\~도",
  "**미완성(예)",
  "foo_bar_baz snake_case_ident 한국어_일반_단어",
  "a__(en)__b ~~strike!~~word 한국어",
  "한글 1만~2만, 3~4일",
])("keeps protected or non-flanking input byte-identical: %s", (input) => {
  expect(markdownWithCommonMarkCjkEmphasis(input)).toBe(input);
});

it("keeps completed runs stable while the following token streams", () => {
  const sentence = "**버스트 + `IMG_3390~3392` 수정(#6016)**";
  for (const suffix of ["까", "까지", "까지 **", "까지 **다음", "까지 **다음**"]) {
    expect(markdownWithCommonMarkCjkEmphasis(sentence + suffix)).toBe(
      sentence.replace(")**", ")\u2060**") + suffix,
    );
  }
});

it("preserves a BOM, code syntax and escaped literals across multiple repairs", () => {
  const source = "\uFEFF이거**`~~한**_~`**야 \\* **끝!**을";
  expect(markdownWithCommonMarkCjkEmphasis(source)).toBe(
    "\uFEFF이거**\u2060`~~한**_~`\u2060**야 \\* **끝!\u2060**을",
  );
});

it("skips long non-candidates and handles repeated protected spans in source order", () => {
  const hostile = "가" + "*".repeat(100_000) + "!" + "_".repeat(100_000) + "한국어";
  expect(markdownWithCommonMarkCjkEmphasis(hostile)).toBe(hostile);
  const unit = "**가 + `a_b~c` (1)**도 ";
  expect(markdownWithCommonMarkCjkEmphasis(unit.repeat(512))).toBe(
    unit.replace(")**", ")\u2060**").repeat(512),
  );
});

it("preserves formula bytes when a code span contains a dollar before the actual closer", () => {
  for (const marker of ["$", "$$"]) {
    const formula = marker + "x `b$ c` 한국어__(설명)__은 d" + marker;
    expect(markdownWithCommonMarkCjkEmphasis(formula)).toBe(formula);
    expect(markdownWithCommonMarkCjkEmphasis(formula + " **확인(1)**도")).toBe(
      formula + " **확인(1)\u2060**도",
    );
  }
});

it.each([
  "$x `b$ c` 한국어__(설명)__은 d$",
  "$$x `b$ c` 한국어__(설명)__은 d$$",
  "\\(한국어__(설명)__은\\)",
  "\\[한국어__(설명)__은\\]",
])("does not mistake a price for the formula opener in %s", (formula) => {
  expect(markdownWithCommonMarkCjkEmphasis(formula)).toBe(formula);
  const prefix = "가격 $5, " + formula;
  expect(markdownWithCommonMarkCjkEmphasis(prefix + " **완료(1)**도")).toBe(
    prefix + " **완료(1)\u2060**도",
  );
});

it("preserves apparent math before a CJK particle even when MD4C shows it as text", () => {
  for (const marker of ["$", "$$"]) {
    for (const particle of ["까지", "の", "的"]) {
      for (const price of ["", "가격 $5, "]) {
        for (const first of ["x", "한"]) {
          const formula = marker + first + " `b$ c` 한국어__(설명)__은 d" + marker;
          const prefix = price + formula + particle;
          expect(markdownWithCommonMarkCjkEmphasis(prefix)).toBe(prefix);
          expect(markdownWithCommonMarkCjkEmphasis(prefix + " **확인(1)**도")).toBe(
            prefix + " **확인(1)\u2060**도",
          );
        }
      }
    }
  }
});

describe("CJK emphasis around typeset formulas", () => {
  // Offsets of each closed formula, as a math-enabled display copy hands them to MD4C.
  const formulas = (source: string) =>
    [...source.matchAll(/\$[^$]+\$/g)].map(({ 0: text, index }) => ({
      start: index,
      end: index + text.length,
      open: 1,
      close: 1,
    }));

  it.each([
    ["**확률 $p$**로", [{ start: 8, end: 8, text: "\u2060" }]],
    ["\uFEFF**확률 $p$**로", [{ start: 9, end: 9, text: "\u2060" }]],
    ["**$p_i = a*b$**를", [{ start: 13, end: 13, text: "\u2060" }]],
    ["한**$x$**와", [{ start: 3, end: 3, text: "\u2060" }, { start: 6, end: 6, text: "\u2060" }]],
  ])("repairs emphasis beside an opaque formula: %s", (markdown, edits) => {
    expect(commonMarkCjkEmphasisEdits(markdown)).toEqual([]);
    const math = { formulas: formulas(markdown), textDollars: new Set<number>() };
    expect(commonMarkCjkEmphasisEdits(markdown, math)).toEqual(edits);
  });

  it("reads known text dollars as text and keeps the others cautious", () => {
    const price = "**가격 $5(세금)**를";
    const joiner = [{ start: 11, end: 11, text: "\u2060" }];
    expect(commonMarkCjkEmphasisEdits(price, { formulas: [], textDollars: "all" })).toEqual(joiner);
    expect(commonMarkCjkEmphasisEdits(price, { formulas: [], textDollars: new Set([5]) })).toEqual(joiner);
    expect(commonMarkCjkEmphasisEdits(price, { formulas: [], textDollars: new Set() })).toEqual([]);
  });
});
