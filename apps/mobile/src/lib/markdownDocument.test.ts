import { describe, expect, it } from "vite-plus/test";
import { parseMarkdown } from "react-native-enriched-markdown/src/web/parseMarkdown";
import {
  markdownForNativeParsing,
  markdownForNativeRendering,
  markdownWithFileEmbeds,
  markdownWithInlineFileLinks,
  markdownWithTableBreaks,
} from "./markdownDocument";
import { ENRICHED_INLINE_FILE_LINK_REGEX } from "./enrichedLinkPresentation";
import { nativeDisplayMarkdown } from "../native/nativeDisplayMarkdown";
import { nativeMathMarkdown } from "../native/nativeMathMarkdown";

type NativeNode = Awaited<ReturnType<typeof parseMarkdown>>;

// The flags EnrichedMarkdownText passes on mobile.
const MOBILE_FLAGS = { latexMath: true, admonitions: true, preserveWindowsPaths: true };

function inline(node: NativeNode, showCode = false, showMath = false): string {
  const children = (node.children ?? [])
    .map((child) => inline(child, showCode, showMath))
    .join("");
  switch (node.type) {
    case "Code":
      return showCode ? `<code>${node.content ?? children}</code>` : (node.content ?? children);
    case "Text":
      return (node.content ?? "").replaceAll("\u2060", "");
    case "Strikethrough":
      return `<del>${children}</del>`;
    case "Strong":
      return `<b>${children}</b>`;
    case "Emphasis":
      return `<i>${children}</i>`;
    case "Link":
      return `<a ${node.attributes?.url ?? ""}>${children}</a>`;
    case "LatexMathInline":
      // Show typeset math apart from literal dollars when a test asks for it.
      return showMath
        ? `<m>${node.content ?? children}</m>`
        : `$${node.content ?? children}$`;
    default:
      return node.content ?? children;
  }
}

async function rendered(markdown: string) {
  return inline(
    await parseMarkdown(
      markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX),
      MOBILE_FLAGS,
    ),
  );
}

describe("CJK emphasis in native Markdown", () => {
  it("keeps native formula contents literal and repairs the trailing Korean phrase", async () => {
    const formula = "$x `b$ c` 한국어__(설명)__은 d$";
    const source = formula + " **확인(1)**도";
    expect(markdownForNativeParsing(source)).toBe(formula + " **확인(1)\u2060**도");
    expect(await rendered(source)).toBe(formula + " <b>확인(1)</b>도");
    expect(await rendered("$x `b$ c` d$ **확인(1)**도")).toBe("$x `b$ c` d$ <b>확인(1)</b>도");
  });

  it.each([
    [
      "잠시 뒤 `.3` 올라가면 거기에 **버스트 리렌더 제거(#6011) + Labs/구코드 정리(#6015) + 멀티 봇 Pen 2 캐시(#6017) + 전수 캐시 지연 수정 + `IMG_3390~3392` 수정(#6016)**까지 한꺼번에 얹혀서 재접속·전환 반응까지 훨씬 더 빠릿해질 겁니다.",
      "잠시 뒤 <code>.3</code> 올라가면 거기에 <b>버스트 리렌더 제거(#6011) + Labs/구코드 정리(#6015) + 멀티 봇 Pen 2 캐시(#6017) + 전수 캐시 지연 수정 + <code>IMG_3390~3392</code> 수정(#6016)</b>까지 한꺼번에 얹혀서 재접속·전환 반응까지 훨씬 더 빠릿해질 겁니다.",
    ],
    ["그때**「중요」**하다", "그때<b>「중요」</b>하다"],
    ['이것은**"인용"**입니다', '이것은<b>"인용"</b>입니다'],
    ["日本語**(注)**の", "日本語<b>(注)</b>の"],
    ["中文**（说明）**的", "中文<b>（说明）</b>的"],
    ["~~**값 `x`**~~도", "<del><b>값 <code>x</code></b></del>도"],
    ["이~~**`값`**~~도", "이<del><b><code>값</code></b></del>도"],
    ["가격은 $5, `$PATH` **확인(1)**도", "가격은 $5, <code>$PATH</code> <b>확인(1)</b>도"],
    ["한국어**_값_**은", "한국어<i><b>값</b></i>은"],
    ["~~취소(1)~~도", "<del>취소(1)</del>도"],
    ["中~~【注意】~~文", "中<del>【注意】</del>文"],
    ["**`https://example.com/a_b`**는", "<b><code>https://example.com/a_b</code></b>는"],
    ["이거**`코드`**야", "이거<b><code>코드</code></b>야"],
    ["*기울임(예)*을", "<i>기울임(예)</i>을"],
    ["***굵은기울임(예)***도", "<i><b>굵은기울임(예)</b></i>도"],
    ["𠮷__「例」__𠮷", "𠮷<b>「例」</b>𠮷"],
    ["**끝~**까지", "<b>끝~</b>까지"],
    ["**끝】**은", "<b>끝】</b>은"],
    ["한국어__(설명)__은", "한국어<b>(설명)</b>은"],
    ["日本語_「引用」_に", "日本語<i>「引用」</i>に"],
    ["__한글(강조)__입니다", "<b>한글(강조)</b>입니다"],
    ["foo_bar_baz snake_case_ident", "foo_bar_baz snake_case_ident"],
    ["**미완성(예)", "**미완성(예)"],
    ["**끝!**에서", "<b>끝!</b>에서"],
  ])("renders CJK punctuation in the enriched parser: %s", async (markdown, expected) => {
    const document = await parseMarkdown(
      markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX),
      MOBILE_FLAGS,
    );
    expect(inline(document, true)).toBe(expected);
    const once = markdownForNativeParsing(markdown);
    expect(markdownForNativeParsing(once)).toBe(once);
  });

  it.each([
    ["**한글(강조)**입니다", "<b>한글(강조)</b>입니다"],
    ["**한국어.**입니다", "<b>한국어.</b>입니다"],
    ["**「推しの子」**の", "<b>「推しの子」</b>の"],
    ["**中文（强调）**是", "<b>中文（强调）</b>是"],
    ["한국어**(강조)**입니다", "한국어<b>(강조)</b>입니다"],
    ["***한글(강조)***입니다", "<i><b>한글(강조)</b></i>입니다"],
    ["**가(나)**다**라(마)**바", "<b>가(나)</b>다<b>라(마)</b>바"],
    ["*이것은 **한글(강조)**입니다*", "<i>이것은 <b>한글(강조)</b>입니다</i>"],
    ["값 $x$ 는 **한국어.**입니다", "값 $x$ 는 <b>한국어.</b>입니다"],
    ["C:\\src\\app.ts 와 **한국어.**입니다", "C:\\src\\app.ts 와 <b>한국어.</b>입니다"],
  ])("closes emphasis the way web does: %s", async (markdown, expected) => {
    expect(await rendered(markdown)).toBe(expected);
    const once = markdownForNativeParsing(markdown);
    expect(markdownForNativeParsing(once)).toBe(once);
  });

  it.each([
    "**bold.**text",
    "**Note:** done",
    "**한국어**입니다",
    "`**한글(강조)**입니다`",
    // A repair here could change how the native parser pairs other marks, so they keep today's rendering.
    "*한글(강조)**입니다*",
    "*한(a)***다*",
    "[*한글(강조)**입니다*](https://example.com)",
    "**한글(강조)**입니다 https://example.com",
    "[*http://a.com/*다**",
    "**한.**다**",
    "*가.*a.***나***다",
    "C:\\src\\file*.ts 와 **한국어.**입니다",
    "$**한글(강조)**입니다$",
    "\\$$**한국어.**입니다$",
    "\\$$$**한국어.**입니다$$",
    "**$x$**입니다",
    "한국어**(가 $x** 입니다$",
    "*$x* **한국어.**입니다 $",
    "**||한글.**입니다||",
    "**~~한글.**입니다~~",
  ])("leaves Markdown it does not repair byte for byte: %s", (markdown) => {
    expect(markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX)).toBe(markdown);
  });

  it("repairs emphasis inside a table cell and keeps the table", async () => {
    const document = await parseMarkdown(
      markdownForNativeRendering(
        "| 열 |\n| --- |\n| **한글(강조)**입니다 |",
        ENRICHED_INLINE_FILE_LINK_REGEX,
      ),
      MOBILE_FLAGS,
    );
    expect(document.children?.[0]?.type).toBe("Table");
    expect(inline(document)).toContain("<b>한글(강조)</b>입니다");
  });

  it("repairs emphasis on the file embed path", async () => {
    const content = markdownWithInlineFileLinks(
      markdownForNativeParsing("**한글(강조)**입니다 `src/app.ts`\n\n![화면](images/screen.png)"),
      ENRICHED_INLINE_FILE_LINK_REGEX,
    );
    const { markdown } = markdownWithFileEmbeds(content, () => "screen.png");
    expect(inline(await parseMarkdown(markdownWithTableBreaks(markdown), MOBILE_FLAGS))).toContain(
      "<b>한글(강조)</b>입니다 <a src/app.ts>src/app.ts</a>",
    );
  });
});

it("renders a user's typed indentation as spaces and tabs without changing list or code structure", async () => {
  const source = [
    "   Plan",
    "   **Step**",
    "\tDetail",
    "",
    "- item",
    "    more",
    "",
    "    ```txt",
    "    code",
    "    ```",
  ].join("\n");
  const renderUser = async (preserveIndentation: boolean) =>
    parseMarkdown(
      markdownForNativeRendering(source, ENRICHED_INLINE_FILE_LINK_REGEX, preserveIndentation),
      { ...MOBILE_FLAGS, hardSoftBreaks: true },
    );
  const user = await renderUser(true);
  const assistant = await renderUser(false);
  expect(inline(user)).toContain("   Plan");
  expect(inline(user)).toContain("<b>Step</b>");
  expect(inline(user)).toContain("\tDetail");
  expect(inline(user)).toContain("  more");
  expect(user.children?.map((node) => node.type)).toEqual(
    assistant.children?.map((node) => node.type),
  );
  expect(inline(user.children![1]!)).toContain("code");
  expect(inline(assistant)).not.toContain("   Plan");
});

it.each([
  "Plan\n $x +\n    y$",
  "Plan \\(\n$x +\n    y$",
  "Plan\n $x \\(a\\) +\n    y$",
  "Plan\n $$x + \\text{`$z$`}\n    + y$$",
  "Plan\n   `one\n    two`",
])("leaves native math and code blocks unchanged: %s", async (source) => {
  const flags = { ...MOBILE_FLAGS, hardSoftBreaks: true };
  const baseline = markdownForNativeRendering(source, ENRICHED_INLINE_FILE_LINK_REGEX);
  const restored = markdownForNativeRendering(source, ENRICHED_INLINE_FILE_LINK_REGEX, true);
  expect(await parseMarkdown(restored, flags)).toEqual(await parseMarkdown(baseline, flags));
  expect(restored).toBe(baseline);
});

it.each([
  "Plan\n https://example.com.",
  "Plan\n www.example.com.",
  "Plan\n person@example.com.",
  "Plan\n ftp://example.com/path.",
  "Plan\n https://example.com/a?b=1&c=2.",
  "Plan\n ftp://example.com/path(x(y))",
  "Plan\n~~Continue at\n  ftp://example.com/path~~",
  "Plan\n   **Step**",
  "Plan\n   ~~Step~~",
])("leaves native links and formatting unchanged: %s", async (source) => {
  const flags = { ...MOBILE_FLAGS, hardSoftBreaks: true };
  const baseline = markdownForNativeRendering(source, ENRICHED_INLINE_FILE_LINK_REGEX);
  const restored = markdownForNativeRendering(source, ENRICHED_INLINE_FILE_LINK_REGEX, true);
  expect(await parseMarkdown(restored, flags)).toEqual(await parseMarkdown(baseline, flags));
  expect(restored).toBe(baseline);
});

describe("a leading byte-order mark", () => {
  const BOM = "\uFEFF";
  const render = (markdown: string) =>
    markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);
  const embed = (markdown: string) =>
    markdownWithFileEmbeds(markdown, (href) => (href.endsWith(".pdf") ? "report.pdf" : null))
      .markdown;

  it.each([
    ["HTML links", render, 'Hello <a href="https://example.com">world</a>!'],
    ["HTML link labels", render, '<a href="https://example.com">a[b]</a>'],
    ["HTML links after a bang", render, '!<a href="https://example.com">world</a>'],
    ["inline file links", render, "See `src/app.ts` now"],
    ["prose file paths", render, "See /tmp/notes.md"],
    ["table breaks", render, "Intro\n| a | b |\n| - | - |\n| 1 | 2 |"],
    ["Windows path destinations", render, "Open [app](C:\\work\\app.ts) now"],
    ["angled Windows path destinations", render, "Open [app](<C:\\work\\app.ts>) now"],
    ["image paragraphs", render, "Caption\n![shot](https://example.com/a.png)"],
    ["file embeds", embed, "See ![doc](files/report.pdf) now"],
  ])("leaves %s where they are", (_name, transform, markdown) => {
    expect(transform(markdown)).not.toBe(markdown);
    expect(transform(`${BOM}${markdown}`)).toBe(`${BOM}${transform(markdown)}`);
  });

  it("is kept when the rewrite ends in a second table-break pass", () => {
    const markdown = "Intro text\n| a | c |\n|---|---|\n| `./a\\|b.ts` | b |";
    expect(render(markdown)).toBe(
      "Intro text\n\n| a | c |\n|---|---|\n| [./a|b.ts](<./a|b.ts>) | b |",
    );
    expect(render(`${BOM}${markdown}`)).toBe(`${BOM}${render(markdown)}`);
  });
});

describe("HTML video embeds", () => {
  const render = (markdown: string) =>
    markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);

  it("converts HTML <video src> and <video><source src> tags into markdown media without duplicates", () => {
    expect(render('<video src="demos/clip.mp4" title="Walkthrough" controls></video>')).toContain(
      "![Walkthrough](<demos/clip.mp4>)",
    );
    const multiSource = render(
      '<video controls aria-label="Recording">\n  <source src="demos/first.mp4" type="video/mp4" />\n  <source src="demos/fallback.webm" type="video/webm" />\n</video>',
    );
    expect(multiSource).toContain("![Recording](<demos/first.mp4>)");
    expect(multiSource).not.toContain("fallback.webm");
  });
});

describe("empty GFM table cell normalization", () => {
  const render = (markdown: string) =>
    markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);

  it("pads adjacent empty table pipes while leaving inline code and fences intact", () => {
    const md = [
      "| Col A | Col B | Preview |",
      "| --- | --- | --- |",
      "| Value || ![Shot](/tmp/shot.png) |",
      "| `a || b` | ok | done |",
      "",
      "```ts",
      "const x = a || b;",
      "```",
    ].join("\n");
    const out = render(md);
    expect(out).toContain("| Value | | ![Shot](/tmp/shot.png) |");
    expect(out).toContain("| `a || b` | ok | done |");
    expect(out).toContain("const x = a || b;");
  });
});

// The display copy EnrichedMarkdownText hands the native parser, with math rendering on or off.
async function displayed(markdown: string, latexMath = true) {
  const native = markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);
  return inline(
    await parseMarkdown(nativeDisplayMarkdown(native, latexMath), {
      ...MOBILE_FLAGS,
      latexMath,
    }),
    true,
    true,
  );
}

describe("Korean study notes with inline math (IMG_3409)", () => {
  it.each([
    [
      "다른 조건이 같을 때, 흑인이면 대출 거절의 **로그오즈가 +0.711 증가**하고, **오즈(승산)가 $e^{0.711} \\approx 2.04$배** 된다.",
      "다른 조건이 같을 때, 흑인이면 대출 거절의 <b>로그오즈가 +0.711 증가</b>하고, <b>오즈(승산)가 <m>e^{0.711} \\approx 2.04</m>배</b> 된다.",
    ],
    [
      "확률 $p$로 역산 안 하고 **로그오즈(Xb, 범위 $-\\infty \\sim +\\infty$)**를 그대로 뱉어 버려!",
      "확률 <m>p</m>로 역산 안 하고 <b>로그오즈(Xb, 범위 <m>-\\infty \\sim +\\infty</m>)</b>를 그대로 뱉어 버려!",
    ],
    [
      "(참고: $-2.15$를 역산하면 $p = \\frac{e^{-2.15}}{1+e^{-2.15}} \\approx 0.104$, 즉 거절 확률 10.4%!)",
      "(참고: <m>-2.15</m>를 역산하면 <m>p = \\frac{e^{-2.15}}{1+e^{-2.15}} \\approx 0.104</m>, 즉 거절 확률 10.4%!)",
    ],
    ["**확률 $p$**로 역산해서", "<b>확률 <m>p</m></b>로 역산해서"],
    ["확률$p$로 변수$X$의 평균$\\mu$와", "확률<m>p</m>로 변수<m>X</m>의 평균<m>\\mu</m>와"],
    ["*확률 $p$*로 역산", "<i>확률 <m>p</m></i>로 역산"],
    ["> **확률 $p$**로 역산해서", "<b>확률 <m>p</m></b>로 역산해서"],
    ["**$p_i = a*b$**를 **합 $a+b=c$, $x \\sim y$**를", "<b><m>p_i = a*b</m></b>를 <b>합 <m>a+b=c</m>, <m>x \\sim y</m></b>를"],
    ["**$\\text{한글}$**로 **값 $x^2 = y_1$**은", "<b><m>\\text{한글}</m></b>로 <b>값 <m>x^2 = y_1</m></b>은"],
    ["한국어**$x$**입니다", "한국어<b><m>x</m></b>입니다"],
  ])("typesets the formula and closes the emphasis: %s", async (markdown, expected) => {
    expect(await displayed(markdown)).toBe(expected);
  });

  it.each([
    ["가격은 $10 ~ $20 이고 $10에서 $20까지, 가격은 $5입니다", "가격은 $10 ~ $20 이고 $10에서 $20까지, 가격은 $5입니다"],
    ["`$p$`로 **확률 `$p$`**로", "<code>$p$</code>로 <b>확률 <code>$p$</code></b>로"],
    ["\\$p\\$로 **확률 \\$p\\$**로", "$p$로 <b>확률 $p$</b>로"],
    ["**오즈(승산)가 $e^{0.711", "**오즈(승산)가 $e^{0.711"],
    ["**가격 $5(세금 포함)**를", "<b>가격 $5(세금 포함)</b>를"],
  ])("keeps dollars that are not formulas literal: %s", async (markdown, expected) => {
    expect(await displayed(markdown)).toBe(expected);
  });

  it("leaves fenced code as authored", () => {
    const fence = "```\n**확률 $p$**로\n```";
    expect(nativeMathMarkdown(markdownForNativeRendering(fence, ENRICHED_INLINE_FILE_LINK_REGEX))).toBe(fence);
  });

  it("leaves the copy as authored when math rendering is off", async () => {
    const markdown = "확률 $p$로 **확률 $p$**로";
    expect(nativeDisplayMarkdown(markdown, false)).toBe(markdown);
    expect(await displayed(markdown, false)).toBe(markdown);
  });
});

describe("formulas that cross block or cell boundaries", () => {
  it.each([
    "**식 $$\nx\n- y\n$$**로",
    "**식 $$\n    a \\] b\n$$**로",
    "|a|b|\n|-|-|\n|__값 ($a|b$)__이|끝|",
  ])("leaves the display copy as authored: %j", (markdown) => {
    expect(nativeMathMarkdown(markdown)).toBe(markdown);
  });

  it("leaves a paragraph whose formula holds a pipe as on goat2", async () => {
    // MD4C and remark can split such a line into table cells differently, so the repair waits.
    expect(await displayed("**확률 $p$**로 **$a|b$**를")).toBe(
      "**확률 <m>p</m>**로 **<m>a|b</m>**를",
    );
  });
});

describe("dollars the math scan skips", () => {
  it.each([
    ["- $x$와\n    **확률 $p$**로", "<m>x</m>와**확률 <m>p</m>**로"],
    ["- $x$와\n    $값_{i}+{x}_값$", "<m>x</m>와<m>값_{i}+{x}_값</m>"],
  ])("leaves a list continuation's formulas to MD4C: %j", async (markdown, expected) => {
    expect(nativeMathMarkdown(markdown)).not.toContain("\u2060");
    expect(await displayed(markdown)).toBe(expected);
  });
});

describe("math syntax the masked copy no longer parses", () => {
  it.each([true, false])("never throws on a display opener left by a bracket (math %s)", (math) => {
    const markdown = "**확률 $p$**로\n$$\n\\[\n$$\n ";
    for (let i = 1; i <= markdown.length; i++) {
      const prefix = markdown.slice(0, i);
      expect(() => nativeDisplayMarkdown(prefix, math)).not.toThrow();
    }
  });

  it.each([true, false])("leaves a fenced block after a bracket opener as authored (math %s)", (math) => {
    const markdown = "\\[\n- ~~~sh\n  echo '__경로($HOME)__이'\n  ~~~";
    const shown = nativeDisplayMarkdown(markdown, math);
    expect(shown).not.toContain("\u2060");
    expect(shown).toContain("echo '__경로($HOME)__이'");
  });
});

describe("code and destinations the math scan can misread", () => {
  const fields = (node: NativeNode, out: string[] = []): string[] => {
    const text = (part: NativeNode): string =>
      part.content ?? (part.children ?? []).map(text).join("");
    if (node.type === "Code" || node.type === "CodeBlock") out.push(text(node).replace(/\n$/, ""));
    if (node.type === "Link") out.push(String(node.attributes?.url ?? ""));
    (node.children ?? []).forEach((child) => fields(child, out));
    return out;
  };
  it.each([
    ["    a\n  2. ~~~sh\n     echo '__경로($HOME)__이'\n     ~~~\n", "echo '__경로($HOME)__이'"],
    ["`\\` and `𠮷$x$`", "𠮷$x$"],
    ["[doc][r]\n\n[r]: docs/𠮷$x$.md", "docs/𠮷$x$.md"],
  ])("keeps %j as authored", async (markdown, authored) => {
    for (const latexMath of [true, false]) {
      const native = markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);
      const shown = nativeDisplayMarkdown(native, latexMath);
      expect(fields(await parseMarkdown(shown, { ...MOBILE_FLAGS, latexMath }))).toContain(authored);
    }
  });
});

describe("dollar pairs that cross Markdown boundaries", () => {
  it("keeps a price pair across emphasis and a reference link as text", async () => {
    const markdown = "**$10**부터 [안내][r] **20$**까지\n\n[r]: /guide";
    // As on goat2: the pair is not a formula, and the second run stays cautious.
    expect(await displayed(markdown)).toBe("<b>$10</b>부터 <a /guide>안내</a> **20$**까지");
  });

  it("keeps table columns and links around an escaped pipe in a formula", async () => {
    const markdown = "| $P(A\\|B)$ | 참고 | 상한 | 비고 |\n|---|---|---|---|\n| **$10** | [자료][r] | **20$**까지 | 면제 |\n\n[r]: https://example.org";
    const shown = nativeDisplayMarkdown(markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX), true);
    const rows: string[][] = [];
    const visit = (node: NativeNode) => {
      if (node.type === "TableRow") rows.push((node.children ?? []).map((cell) => inline(cell, true, true)));
      else (node.children ?? []).forEach(visit);
    };
    visit(await parseMarkdown(shown, MOBILE_FLAGS));
    expect(rows).toEqual([
      ["<m>P(A\\|B)</m>", "참고", "상한", "비고"],
      ["<b>$10</b>", "<a https://example.org>자료</a>", "**20$**까지", "면제"],
    ]);
  });
});

describe("structure the parsers read differently", () => {
  it.each([
    "1. 설명\n    \\(참고) `code`\n   **확률 $p$**로",
    "1. 설명\n    \\[참고) `code`\n   **확률 $p$**로",
    "1. 설명\n    $$p$$ `code`\n   **확률 $p$**로",
    "  - a\n\n\n \techo '**확률 $p$**로'",
    "  - a\r\n\r\n\r\n \techo '**확률 $p$**로'",
    "\uFEFF- a\n\n \techo '**확률 $p$**로'",
    "`a|b` | c\n---|---\n**$10 | 20$**로",
    "![차트](https://example.org/plot\\(1.png) `code` **확률 $p$**로",
    "![plot](plot\\[1.png) **식 $$x$$**로",
    "\\(수_{1}+수_{2}\\)",
    "수식$수_{1}+수_{2}$로",
    "**확률 $p$**로 수식$수_{1}+수_{2}$로",
    "1. 식 $$\n    \\(참고) `code`\n   **확률 $p$**로",
    "**$10\\\\|20$**로 | [자료](/guide)\n---|---\nx|y",
    "intro\n    ~~~\n    \\( 설명\n    `code`\n    ~~~\n**확률 $p$**로",
    "~~~\ncode\n    ~~~\n~~~\n\\( 설명 `code`\n**확률 $p$**로",
    "``` a`b\n\\( 설명 `code`\n```\n**확률 $p$**로",
  ])("keeps #6066's copy for %j", (markdown) => {
    const native = markdownForNativeRendering(markdown, ENRICHED_INLINE_FILE_LINK_REGEX);
    // nativeMathMarkdown without the repair is #6066's copy byte for byte.
    expect(nativeDisplayMarkdown(native, true)).toBe(nativeMathMarkdown(native, false));
  });
});
