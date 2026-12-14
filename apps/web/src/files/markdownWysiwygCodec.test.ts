// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import {
  decodeRawAttr,
  markdownBodyToWysiwygHtml,
  splitMarkdownFrontmatter,
  wysiwygDocToMarkdown,
} from "./markdownWysiwygCodec";
import {
  RawInlineMarkdownExtension,
  RawMarkdownBlockExtension,
  TaskItemExtension,
  TaskListExtension,
} from "./markdownWysiwygExtensions";

function roundTrip(markdown: string): string {
  const envelope = splitMarkdownFrontmatter(markdown);
  const html = markdownBodyToWysiwygHtml(envelope.body);
  const editor = new Editor({
    extensions: [
      StarterKit.configure({ link: { openOnClick: false } }),
      TaskListExtension,
      TaskItemExtension,
      RawMarkdownBlockExtension,
      RawInlineMarkdownExtension,
    ],
    content: html,
  });
  const out = wysiwygDocToMarkdown(editor.getJSON(), envelope);
  editor.destroy();
  return out;
}

describe("markdownWysiwygCodec", () => {
  it("preserves YAML frontmatter, GFM tables, Mermaid diagrams, GitHub callouts, and inline images verbatim", () => {
    const input = [
      "---",
      "title: GOAT 2 Design Doc",
      "tags: [ux, markdown]",
      "---",
      "# Overview",
      "",
      "Hello **bold**, *italic*, ~~strike~~, `inline()`, and [GOAT](https://goat.example.com) with ![logo](./logo.png).",
      "",
      "- [x] Ship WYSIWYG default",
      "- [ ] Polish docs",
      "",
      "| Feature | Status |",
      "| --- | --- |",
      "| WYSIWYG | Ready |",
      "",
      "> [!NOTE]",
      "> Keep complex blocks lossless.",
      "",
      "```mermaid",
      "flowchart LR",
      "  A --> B",
      "```",
      "",
      "```ts",
      "export const ok = true;",
      "```",
      "",
    ].join("\n");

    const output = roundTrip(input);
    expect(output).toContain("---\ntitle: GOAT 2 Design Doc\ntags: [ux, markdown]\n---");
    expect(output).toContain("# Overview");
    expect(output).toContain("**bold**");
    expect(output).toContain("*italic*");
    expect(output).toContain("~~strike~~");
    expect(output).toContain("`inline()`");
    expect(output).toContain("[GOAT](https://goat.example.com)");
    expect(output).toContain("![logo](./logo.png)");
    expect(output).toContain("- [x] Ship WYSIWYG default");
    expect(output).toContain("- [ ] Polish docs");
    expect(output).toContain("| Feature | Status |\n| --- | --- |\n| WYSIWYG | Ready |");
    expect(output).toContain("> [!NOTE]\n> Keep complex blocks lossless.");
    expect(output).toContain("```mermaid\nflowchart LR\n  A --> B\n```");
    expect(output).toContain("```ts\nexport const ok = true;\n```");
  });

  it("preserves Korean/CJK text inside raw blocks and CRLF line endings", () => {
    const input = "# 한글 제목\r\n\r\n| 항목 | 상태 |\r\n| --- | --- |\r\n| 위지위그 | 완료 |\r\n";
    const output = roundTrip(input);
    expect(output).toBe(input);
    expect(decodeRawAttr(encodeURIComponent("한글 테스트 🚀"))).toBe("한글 테스트 🚀");
  });

  it("preserves blank line after frontmatter, nested backtick fences, and rich formatted links", () => {
    const input = [
      "---",
      "title: Spec",
      "---",
      "",
      "Read [**bold** guide](https://goat.example.com/guide).",
      "",
      "````markdown",
      "```ts",
      "const nested = true;",
      "```",
      "````",
      "",
    ].join("\n");
    const output = roundTrip(input);
    expect(output).toBe(input);
  });

  it("handles fenced code blocks with info-string metadata without hanging and preserves them verbatim", () => {
    const input = [
      '```ts title="app.ts" {1,3}',
      "export const answer = 42;",
      "```",
      "",
    ].join("\n");
    expect(roundTrip(input)).toBe(input);
  });

  it("preserves links wrapping inline code, linked badges, nested task lists, ordered list start, paths with underscores, single-line math, and frontmatter-only edits", () => {
    const input = [
      "See [`useEditor`](https://tiptap.dev) and [![CI](https://example.com/badge.svg)](https://example.com/actions).",
      "",
      "Check apps/_internal/foo_bar.ts without italicizing.",
      "",
      "- [ ] Parent task",
      "  - [x] Nested child task",
      "",
      "3. Third item",
      "4. Fourth item",
      "",
      "$$E = mc^2$$",
      "",
    ].join("\n");
    const output = roundTrip(input);
    expect(output).not.toContain("\u0000TOK");
    expect(output).toBe(input);

    // Frontmatter-only file without trailing newline must insert a newline before newly typed body.
    const fmOnly = splitMarkdownFrontmatter("---\ntitle: Spec\n---");
    const withAddedBody = wysiwygDocToMarkdown(
      { type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text: "Hello" }] }] },
      fmOnly,
    );
    expect(withAddedBody).toBe("---\ntitle: Spec\n---\nHello");
  });
});

it("recognizes CJK punctuation next to italic underscores without splitting identifiers", () => {
  const input = "日本語_「引用」_に 한국어_(설명)_은 foo_bar_baz";
  expect(markdownBodyToWysiwygHtml(input)).toContain("日本語<em>「引用」</em>に 한국어<em>(설명)</em>은 foo_bar_baz");
});
