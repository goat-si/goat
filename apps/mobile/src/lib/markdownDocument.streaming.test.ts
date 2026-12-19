import { describe, expect, it } from "vite-plus/test";
import { ENRICHED_INLINE_FILE_LINK_REGEX } from "./enrichedLinkPresentation";
import { runMemoryWarningEvictions } from "./memoryWarningHooks";
import {
  clearMarkdownCachesForTesting,
  getMarkdownParseStatsForTesting,
  markdownDocumentImageSources,
  markdownForNativeParsing,
  markdownForNativeRendering,
  markdownForNativeRenderingWithFileEmbeds,
  markdownWithFileEmbeds,
  markdownWithInlineFileLinks,
  markdownWithTableBreaks,
  resetMarkdownParseStatsForTesting,
  renderNativeMarkdownUnsplitForTesting,
} from "./markdownDocument";
import { markdownImageSources } from "./markdownImageSources";

const embedLabel = (href: string) => (href.endsWith(".pdf") ? "Document.pdf" : null);

function uncachedFullRenderWithEmbeds(
  markdown: string,
  labeler: (href: string, standalone: boolean) => string | null = embedLabel,
) {
  clearMarkdownCachesForTesting();
  const content = markdownWithInlineFileLinks(
    markdownForNativeParsing(markdown),
    ENRICHED_INLINE_FILE_LINK_REGEX,
  );
  const files = markdownWithFileEmbeds(content, labeler);
  const result = {
    markdown: markdownWithTableBreaks(files.markdown),
    fileHrefs: [...files.fileHrefs].sort(),
  };
  clearMarkdownCachesForTesting();
  return result;
}

describe("markdownDocument incremental streaming cache", () => {
  it("keeps byte-for-byte parity with cold full-document transforms across streaming torture fixtures", () => {
    const fixtures: ReadonlyArray<{ readonly name: string; readonly doc: string }> = [
      {
        name: "CJK particles after closed marks and inline code",
        doc: "처음.\n\n잠시 뒤 `.3` 올라가면 거기에 **버스트 리렌더 제거(#6011) + Labs/구코드 정리(#6015) + 멀티 봇 Pen 2 캐시(#6017) + 전수 캐시 지연 수정 + `IMG_3390~3392` 수정(#6016)**까지 한꺼번에 얹혀서 재접속·전환 반응까지 훨씬 더 빠릿해질 겁니다.\n\n日本語_「引用」_に ~~취소(1)~~도",
      },
      {
        name: "multi-block coordinator reply with fences, tables, paths, HTML, CJK, images, pdf embeds",
        doc: [
          "## Summary",
          "",
          "Updated `apps/mobile/src/features/threads/ThreadFeed.tsx:2660` and **한글(강조)**입니다 with <a href=\"https://example.com/a\">link</a>.<br>Next line.",
          "",
          "```ts",
          "// ``` inside fence",
          "<!-- comment inside fence should not block caching -->",
          "const path = 'apps/mobile/src/lib/markdownDocument.ts';",
          "```",
          "",
          "Intro before table `src/math.ts:2`",
          "| File | Status |",
          "| --- | --- |",
          "| `./README.md` | OK |",
          "",
          "See screenshot below:",
          "![chart](artifacts/chart.png)",
          "![spec](docs/spec.pdf)",
          "",
          "1. First ordered item",
          "",
          "2. Second loose ordered item with `src/a.ts`",
          "",
          "    indented code block line 1",
          "",
          "    indented code block line 2",
          "",
          "> - Nested blockquote list",
          ">   ````md",
          ">   ```ts",
          ">   `src/math.ts:2`",
          ">   ```",
          ">   ````",
          "",
          "Final paragraph referencing /Users/dev/project/notes.md.",
        ].join("\n"),
      },
      {
        name: "late reference definition invalidates incremental split cleanly",
        doc: [
          "First paragraph with [delayed link][ref1] and ![delayed image][img1].",
          "",
          "Second paragraph with `src/a.ts`.",
          "",
          "[ref1]: https://example.com/ref",
          "[img1]: https://example.com/pic.png",
        ].join("\n"),
      },
      {
        name: "HTML comment and details across blank lines fall back cleanly",
        doc: [
          "Before comment `src/a.ts`.",
          "",
          "<!-- start comment",
          "",
          "still comment `src/b.ts` -->",
          "",
          "After comment `src/c.ts`.",
        ].join("\n"),
      },
      {
        name: "leading BOM and CRLF",
        doc: "\uFEFFIntro `src/a.ts`\r\n\r\nMore text `src/b.ts`\r\n| a |\r\n|---|\r\n| b |",
      },
    ];

    for (const { name, doc } of fixtures) {
      // Stream in small prime-sized chunks to hit mid-token, mid-fence, mid-list-marker boundaries.
      const prefixes: string[] = [];
      for (let len = 1; len <= doc.length; len += 17) {
        prefixes.push(doc.slice(0, len));
      }
      if (prefixes.at(-1) !== doc) prefixes.push(doc);

      // Compute truly unsplit ground truth cold for every prefix first.
      const expectedWithEmbeds = prefixes.map((prefix) => uncachedFullRenderWithEmbeds(prefix));
      const expectedPlain = prefixes.map((prefix) => {
        clearMarkdownCachesForTesting();
        const out = renderNativeMarkdownUnsplitForTesting(
          prefix,
          ENRICHED_INLINE_FILE_LINK_REGEX,
          false,
        );
        clearMarkdownCachesForTesting();
        return out;
      });
      const expectedWhitespace = prefixes.map((prefix) => {
        clearMarkdownCachesForTesting();
        const out = renderNativeMarkdownUnsplitForTesting(
          prefix,
          ENRICHED_INLINE_FILE_LINK_REGEX,
          true,
        );
        clearMarkdownCachesForTesting();
        return out;
      });
      const expectedImages = prefixes.map((prefix) => {
        clearMarkdownCachesForTesting();
        const out = markdownImageSources(prefix);
        clearMarkdownCachesForTesting();
        return out;
      });

      // Stream sequentially with warm caches and assert 100% parity at every step.
      clearMarkdownCachesForTesting();
      for (let i = 0; i < prefixes.length; i += 1) {
        const prefix = prefixes[i]!;
        const actual = markdownForNativeRenderingWithFileEmbeds(
          prefix,
          ENRICHED_INLINE_FILE_LINK_REGEX,
          embedLabel,
        );
        expect(actual.markdown, `${name} embeds markdown @len=${prefix.length}`).toBe(
          expectedWithEmbeds[i]!.markdown,
        );
        expect([...actual.fileHrefs].sort(), `${name} embeds fileHrefs @len=${prefix.length}`).toEqual(
          expectedWithEmbeds[i]!.fileHrefs,
        );
      }

      clearMarkdownCachesForTesting();
      for (let i = 0; i < prefixes.length; i += 1) {
        const prefix = prefixes[i]!;
        expect(
          markdownForNativeRendering(prefix, ENRICHED_INLINE_FILE_LINK_REGEX, false),
          `${name} plain @len=${prefix.length}`,
        ).toBe(expectedPlain[i]);
      }

      clearMarkdownCachesForTesting();
      for (let i = 0; i < prefixes.length; i += 1) {
        const prefix = prefixes[i]!;
        expect(
          markdownForNativeRendering(prefix, ENRICHED_INLINE_FILE_LINK_REGEX, true),
          `${name} whitespace @len=${prefix.length}`,
        ).toBe(expectedWhitespace[i]);
      }

      clearMarkdownCachesForTesting();
      for (let i = 0; i < prefixes.length; i += 1) {
        const prefix = prefixes[i]!;
        expect(markdownDocumentImageSources(prefix), `${name} images @len=${prefix.length}`).toEqual(
          expectedImages[i],
        );
      }
    }
  });

  it("avoids quadratic full-document remark-parse work across 100 append-only streaming chunks", () => {
    const blocks: string[] = [];
    for (let i = 0; i < 25; i += 1) {
      blocks.push(
        `### Step ${i + 1}\n\n` +
          `Checked \`apps/mobile/src/features/threads/ThreadFeed.tsx:${100 + i}\` and verified <a href="https://example.com/${i}">trace ${i}</a>.\n\n` +
          "```ts\n" +
          `export const step${i} = ${i};\n` +
          "```\n\n" +
          `![chart-${i}](artifacts/chart-${i}.png)\n\n` +
          `Summary line for step ${i}\n| Metric | Value |\n| --- | --- |\n| \`src/m${i}.ts\` | ${i}ms |`,
      );
    }
    const fullDoc = blocks.join("\n\n");
    const chunkCount = 100;
    const chunkSize = Math.ceil(fullDoc.length / chunkCount);

    clearMarkdownCachesForTesting();
    resetMarkdownParseStatsForTesting();

    let totalInputChars = 0;
    let lastMarkdown = "";
    for (let i = 1; i <= chunkCount; i += 1) {
      const prefix = fullDoc.slice(0, Math.min(fullDoc.length, i * chunkSize));
      totalInputChars += prefix.length;
      const rendered = markdownForNativeRenderingWithFileEmbeds(
        prefix,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        embedLabel,
      );
      markdownDocumentImageSources(prefix);
      lastMarkdown = rendered.markdown;
    }

    const stats = getMarkdownParseStatsForTesting();
    // Without settled-prefix caching, 4-5 parses/chunk would parse > 2x totalInputChars.
    // With settled-prefix + AST sharing, parsed chars must stay well below 25% of cumulative input chars.
    expect(stats.totalParsedChars).toBeLessThan(totalInputChars * 0.25);

    // Final output must exactly match a cold uncached full-document pass.
    const cold = uncachedFullRenderWithEmbeds(fullDoc);
    expect(lastMarkdown).toBe(cold.markdown);
  });

  it("does not mutate parseCache when preserving leading whitespace", () => {
    clearMarkdownCachesForTesting();
    const prose = "  hello world";
    const expectedProse = renderNativeMarkdownUnsplitForTesting(
      prose,
      ENRICHED_INLINE_FILE_LINK_REGEX,
      true,
    );
    expect(expectedProse).toContain("&#32;&#32;");
    clearMarkdownCachesForTesting();
    expect(markdownForNativeRendering(prose, ENRICHED_INLINE_FILE_LINK_REGEX, true)).toBe(
      expectedProse,
    );
    // Different fileLink bypasses streamRenderCache and hits parseCache if poisoned.
    expect(markdownForNativeRendering(prose, /nonmatching-pattern/, true)).toBe(expectedProse);

    const imgDoc = "  ![spec](docs/spec.pdf)";
    markdownForNativeRendering(imgDoc, ENRICHED_INLINE_FILE_LINK_REGEX, true);
    // markdownWithFileEmbeds must still see standalone === true (not an injected text node).
    const seenStandalone: boolean[] = [];
    markdownWithFileEmbeds(imgDoc, (_href, standalone) => {
      seenStandalone.push(standalone);
      return "spec.pdf";
    });
    expect(seenStandalone).toEqual([true]);
  });

  it("matches unsplit ground truth on list-nested fences, HTML-mixed fences, and HTML-synthesized links", () => {
    const trickyDocs = [
      "- ```\n  code\n  ```\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n",
      "- item\n  ```ts\n  code\n\npara\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n",
      "- item\n  ```\n  code\n    ```\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n",
      "## Steps\n- item\n  ```ts\n  code\n\npara\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n",
      "Intro:\n- ```\n  code\n  ```\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n",
      '<div title="a\n```\nb">hello</div>\n\n```\n`src/a.ts`\n\n`src/b.ts`\n```\n',
      "<p>```ts\nhello</p>\n\ntail `src/a.ts`\n",
      "Intro\n\n!`docs/spec.pdf`\n",
      "[ref]<span></span>: https://example.com\n\nSee [ref] and `src/a.ts`\n",
      "![spec][doc]\n\n[doc]<span></span>: docs/spec.pdf\n",
      "[`src/a.ts`][ref]\n\n[ref]<span></span>: https://example.com\n",
      "[ref]<span\n>: https://example.com\n\n[`src/a.ts`][ref]\n",
      "- item 1\n\n<span></span>    `src/a.ts`\n",
      "- item 1\n\n<span></span>  ![spec](docs/spec.pdf)\n",
    ];
    for (const doc of trickyDocs) {
      const expectedPlain = (() => {
        clearMarkdownCachesForTesting();
        return renderNativeMarkdownUnsplitForTesting(doc, ENRICHED_INLINE_FILE_LINK_REGEX, false);
      })();
      const expectedEmbeds = uncachedFullRenderWithEmbeds(doc);

      clearMarkdownCachesForTesting();
      expect(markdownForNativeRendering(doc, ENRICHED_INLINE_FILE_LINK_REGEX, false), doc).toBe(
        expectedPlain,
      );

      clearMarkdownCachesForTesting();
      const actualEmbeds = markdownForNativeRenderingWithFileEmbeds(
        doc,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        embedLabel,
      );
      expect(actualEmbeds.markdown, doc).toBe(expectedEmbeds.markdown);
      expect([...actualEmbeds.fileHrefs].sort(), doc).toEqual(expectedEmbeds.fileHrefs);
    }
  });

  it("validates tail continuations on cached settled-prefix hits", () => {
    clearMarkdownCachesForTesting();
    // Seed settledSource = "- item\n\n" in both render and image caches.
    markdownForNativeRendering("- item\n\npara\n", ENRICHED_INLINE_FILE_LINK_REGEX, false);
    markdownForNativeRendering("- item\n\npara\n", ENRICHED_INLINE_FILE_LINK_REGEX, true);
    markdownForNativeRenderingWithFileEmbeds(
      "- item\n\npara\n",
      ENRICHED_INLINE_FILE_LINK_REGEX,
      embedLabel,
    );
    markdownDocumentImageSources("- item\n\n![seed](seed.png)\n");

    const continuationCases = [
      "- item\n\n    `src/a.ts`\n",
      "- item\n\n\n    `src/a.ts`\n",
      "- item\n\n    ![img](real.png)\n",
      "- item\n\n  ![sound](docs/spec.pdf)\n",
      "- item\n\n  hello\n",
      "- item\n\n<span></span>    `src/a.ts`\n",
      "- item\n\n<span></span>    ![img](https://example.com/a.png)\n",
      "- item\n\n<span></span>  ![spec](docs/spec.pdf)\n",
    ];
    for (const doc of continuationCases) {
      const actualPlain = markdownForNativeRendering(doc, ENRICHED_INLINE_FILE_LINK_REGEX, false);
      const actualWs = markdownForNativeRendering(doc, ENRICHED_INLINE_FILE_LINK_REGEX, true);
      const actualEmbeds = markdownForNativeRenderingWithFileEmbeds(
        doc,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        (href, standalone) => (href.endsWith(".pdf") ? (standalone ? "STANDALONE" : "INLINE") : null),
      );
      const actualImages = markdownDocumentImageSources(doc);

      clearMarkdownCachesForTesting();
      const expectedPlain = renderNativeMarkdownUnsplitForTesting(
        doc,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        false,
      );
      clearMarkdownCachesForTesting();
      const expectedWs = renderNativeMarkdownUnsplitForTesting(
        doc,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        true,
      );
      const expectedEmbeds = uncachedFullRenderWithEmbeds(doc, (href, standalone) =>
        href.endsWith(".pdf") ? (standalone ? "STANDALONE" : "INLINE") : null,
      );
      clearMarkdownCachesForTesting();
      const expectedImages = markdownImageSources(doc);

      expect(actualPlain, `plain ${JSON.stringify(doc)}`).toBe(expectedPlain);
      expect(actualWs, `ws ${JSON.stringify(doc)}`).toBe(expectedWs);
      expect(actualEmbeds.markdown, `embeds ${JSON.stringify(doc)}`).toBe(expectedEmbeds.markdown);
      expect(actualImages, `images ${JSON.stringify(doc)}`).toEqual(expectedImages);

      // Re-seed caches for next iteration so every case hits warm caches.
      clearMarkdownCachesForTesting();
      markdownForNativeRendering("- item\n\npara\n", ENRICHED_INLINE_FILE_LINK_REGEX, false);
      markdownForNativeRendering("- item\n\npara\n", ENRICHED_INLINE_FILE_LINK_REGEX, true);
      markdownForNativeRenderingWithFileEmbeds(
        "- item\n\npara\n",
        ENRICHED_INLINE_FILE_LINK_REGEX,
        embedLabel,
      );
      markdownDocumentImageSources("- item\n\n![seed](seed.png)\n");
    }

    // Mid-document BOM must not be stripped by tail split.
    clearMarkdownCachesForTesting();
    markdownForNativeRendering("hello\n\nworld\n", ENRICHED_INLINE_FILE_LINK_REGEX, false);
    const bomDoc = "hello\n\n\uFEFF`src/a.ts`\n";
    const actualBom = markdownForNativeRendering(bomDoc, ENRICHED_INLINE_FILE_LINK_REGEX, false);
    clearMarkdownCachesForTesting();
    const expectedBom = renderNativeMarkdownUnsplitForTesting(
      bomDoc,
      ENRICHED_INLINE_FILE_LINK_REGEX,
      false,
    );
    expect(actualBom).toBe(expectedBom);
  });

  it("locks settledFileEmbedLabel for HTML <video> and <img/> tags across labeler changes", () => {
    const labelA = (href: string) =>
      href.endsWith(".mp4") || href.endsWith(".pdf") ? "LABELA" : null;
    const labelB = (href: string) =>
      href.endsWith(".mp4") || href.endsWith(".pdf") ? "LABELB" : null;

    for (const prefix of [
      '<video src="clips/demo.mp4"></video>\n\n',
      '<video><source src="clips/demo.mp4"></video>\n\n',
      '<img src="docs/spec.pdf">\n\n',
    ]) {
      clearMarkdownCachesForTesting();
      const first = markdownForNativeRenderingWithFileEmbeds(
        `${prefix}paragraph one\n`,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        labelA,
      );
      expect(first.markdown).toContain("LABELA");

      const second = markdownForNativeRenderingWithFileEmbeds(
        `${prefix}paragraph one\nmore text`,
        ENRICHED_INLINE_FILE_LINK_REGEX,
        labelB,
      );
      expect(second.markdown).toContain("LABELB");
      expect(second.markdown).not.toContain("LABELA");
    }
  });

  it("handles warm-cache HTML-synthesized ref defs and mixed video+image segments", () => {
    // Warm streaming cache invalidated when an HTML-synthesized ref def streams in later.
    clearMarkdownCachesForTesting();
    markdownDocumentImageSources("![alt][img]\n\npara one\n");
    const withHtmlRef = "![alt][img]\n\npara one\n\n[img]<span></span>: https://example.com/pic.png\n";
    const actualImg = markdownDocumentImageSources(withHtmlRef);
    clearMarkdownCachesForTesting();
    expect(actualImg).toEqual(markdownImageSources(withHtmlRef));

    // Mixed <video> in Block 1 + ![img] in Block 2 must extract both URLs identically to markdownImageSources.
    const mixedVideoImg =
      '<video src="https://example.com/a.mp4"></video>\n\n![img](https://example.com/b.png)\n';
    clearMarkdownCachesForTesting();
    const actualMixed = markdownDocumentImageSources(mixedVideoImg);
    clearMarkdownCachesForTesting();
    expect(actualMixed).toEqual(markdownImageSources(mixedVideoImg));
    expect(actualMixed).toEqual(["https://example.com/a.mp4", "https://example.com/b.png"]);
  });

  it("retains at least 16 active documents without thrashing and evicts caches on memory warning", () => {
    clearMarkdownCachesForTesting();
    resetMarkdownParseStatsForTesting();
    const docs = Array.from(
      { length: 16 },
      (_, index) => `Paragraph ${index} references \`src/file-${index}.ts\` and <a href="https://example.com/${index}">link</a>.`,
    );
    for (const doc of docs) {
      markdownForNativeRendering(doc, ENRICHED_INLINE_FILE_LINK_REGEX, false);
    }
    const callsAfterWarm = getMarkdownParseStatsForTesting().totalParseCalls;
    expect(callsAfterWarm).toBeGreaterThan(0);

    // Re-visiting all 16 documents must hit the LRU cache with zero fresh remark parses.
    for (const doc of docs) {
      markdownForNativeRendering(doc, ENRICHED_INLINE_FILE_LINK_REGEX, false);
    }
    expect(getMarkdownParseStatsForTesting().totalParseCalls).toBe(callsAfterWarm);

    // Memory warning eviction releases all cached markdown entries.
    runMemoryWarningEvictions();
    markdownForNativeRendering(docs[0]!, ENRICHED_INLINE_FILE_LINK_REGEX, false);
    expect(getMarkdownParseStatsForTesting().totalParseCalls).toBeGreaterThan(callsAfterWarm);
  });
});
