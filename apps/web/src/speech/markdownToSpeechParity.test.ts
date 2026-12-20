import { describe, expect, it } from "vitest";
import { parseFenceOpenerLine } from "@goat2/client/fence-opener";
import { cleanInlineMarkdown, markdownToSpokenText } from "./markdownToSpeech.ts";

interface OriginalSpeechOptions {
  readonly codeBlockSummary?: (language: string | null) => string;
}

const ORIGINAL_FENCE_LANG_RE = /^([A-Za-z0-9_+.#-]*)/;
const ORIGINAL_TABLE_SEPARATOR = /^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/;
const ORIGINAL_HORIZONTAL_RULE = /^\s*(?:[-*_]\s*){3,}$/;

function originalDefaultCodeBlockSummary(language: string | null): string {
  return language ? `Code block in ${language} omitted.` : "Code block omitted.";
}

// Original cleanInlineMarkdown, retained verbatim as the differential oracle.
function originalCleanInlineMarkdown(line: string): string {
  // Preserve inline code spans (e.g. `Array<string>`, `<ReadAloudButton />`) before HTML/math/emphasis stripping.
  const codeSpans: string[] = [];
  const withPlaceholders = line.replace(/(`+)([^`]+?)\1/g, (_match, _ticks: string, inner: string) => {
    const idx = codeSpans.push(inner.trim()) - 1;
    return `\uE000CODE${idx}\uE001`;
  });

  const cleaned = withPlaceholders
    // Remove HTML comments
    .replace(/<!--[\s\S]*?-->/g, " ")
    // Strip script/style blocks if inline
    .replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi, " ")
    // Images: keep alt text when present
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    // Links: keep readable label only (never read raw URLs)
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    // Reference-style links: [label][ref] -> label
    .replace(/\[([^\]]+)\]\[[^\]]*\]/g, "$1")
    // Autolinks: <https://...> -> omit raw URL
    .replace(/<https?:\/\/[^>\s]+>/gi, " ")
    // Bare URLs: omit noisy query/path strings
    .replace(/\bhttps?:\/\/[^\s)]+/gi, " ")
    // Footnote refs: [^1]
    .replace(/\[\^[^\]]+\]/g, "")
    // Inline math: keep currency ranges like "$10 to $20" intact while stripping "$x + y$" / "$\alpha$"
    .replace(/\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g, (match, inner: string) => {
      if (/^\d+(?:[.,]\d+)?\s+\S/.test(inner)) return match;
      return inner.replace(/\\[A-Za-z]+/g, " ");
    })
    // Remaining HTML tags: keep inner text
    .replace(/<\/?[A-Za-z][^>]*>/g, " ")
    // Bold, italic, strikethrough markers
    .replace(/(\*\*|__|~~)(.*?)\1/g, "$2")
    .replace(/(^|[\s(])(\*|_)([^*_\s][^*_]*?)\2(?=[\s).,!?;:]|$)/g, "$1$3");

  return cleaned
    .replace(/\uE000CODE(\d+)\uE001/g, (_match, rawIdx: string) => codeSpans[Number(rawIdx)] ?? "")
    .replace(/\s+/g, " ")
    .trim();
}

// Original markdownToSpokenText, retained verbatim apart from its oracle-specific names.
function originalMarkdownToSpokenText(markdown: string, options?: OriginalSpeechOptions): string {
  if (!markdown.trim()) return "";
  const summarizeCode = options?.codeBlockSummary ?? originalDefaultCodeBlockSummary;
  const withoutComments = markdown
    .replace(/<!--[\s\S]*?-->/g, "\n")
    .replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi, "\n")
    .replace(/\$\$[\s\S]*?\$\$/g, " ");

  const lines = withoutComments.replace(/\r\n?/g, "\n").split("\n");
  const segments: string[] = [];
  let activeFenceChar: string | null = null;
  let activeFenceLen = 0;

  for (const rawLine of lines) {
    if (activeFenceChar !== null) {
      const trimmed = rawLine.trim();
      if (trimmed.startsWith(activeFenceChar)) {
        let runLen = 0;
        while (runLen < trimmed.length && trimmed[runLen] === activeFenceChar) {
          runLen += 1;
        }
        if (runLen >= activeFenceLen && trimmed.slice(runLen).trim() === "") {
          activeFenceChar = null;
          activeFenceLen = 0;
        }
      }
      continue;
    }

    const fenceMatch = parseFenceOpenerLine(rawLine, { indent: "whitespace", forbiddenInInfo: "\n" });
    if (fenceMatch) {
      const marker = fenceMatch.fence;
      const rest = fenceMatch.info;
      // CommonMark §4.5: backtick code fence info strings cannot contain backticks (avoids swallowing inline ```code```).
      const isBacktickWithInnerTicks = marker.startsWith("`") && rest.includes("`");
      if (!isBacktickWithInnerTicks) {
        const language = ORIGINAL_FENCE_LANG_RE.exec(rest.trim())?.[1]?.trim() || null;
        activeFenceChar = marker[0] ?? "`";
        activeFenceLen = marker.length;
        const summary = summarizeCode(language).trim();
        if (summary) segments.push(summary);
        continue;
      }
    }

    const trimmed = rawLine.trim();
    if (!trimmed || ORIGINAL_HORIZONTAL_RULE.test(trimmed) || ORIGINAL_TABLE_SEPARATOR.test(trimmed)) {
      continue;
    }

    // Markdown table rows -> comma-separated cells
    if (trimmed.includes("|") && (trimmed.startsWith("|") || trimmed.endsWith("|"))) {
      const cells = trimmed
        .replace(/^\|/, "")
        .replace(/\|$/, "")
        .split("|")
        .map((cell) => originalCleanInlineMarkdown(cell))
        .filter((cell) => cell.length > 0);
      if (cells.length > 0) {
        segments.push(cells.join(", "));
      }
      continue;
    }

    // Strip leading blockquote, heading, task list, and bullet markers
    const stripped = trimmed
      .replace(/^(?:>\s*)+/, "")
      .replace(/^#{1,6}\s+/, "")
      .replace(/^(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/, "");

    const cleaned = originalCleanInlineMarkdown(stripped);
    if (cleaned) {
      segments.push(cleaned);
    }
  }

  return segments.join(" ").replace(/\s+/g, " ").trim();
}

function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
    return (state >>> 0) / 0x1_0000_0000;
  };
}

function randomMarkdown(count: number): string[] {
  const random = seededRandom(0x5ee9c4);
  const chars = Array.from("`*_~$![]()<>/:;-+#=.? abcXYZ09\t\r\n\u00a0\u2028한글🚀");
  const output: string[] = [];
  for (let caseIndex = 0; caseIndex < count; caseIndex += 1) {
    const length = Math.floor(random() * 100);
    let text = "";
    for (let i = 0; i < length; i += 1) text += chars[Math.floor(random() * chars.length)] ?? "";
    output.push(text);
  }
  return output;
}

const fixedVectors = [
  "",
  "plain text",
  "## Heading\n- **bold** [link](https://example.com) ![alt](image.png)\r\n> `code`",
  "| Name | Status |\n| --- | :---: |\n| 한글 | 🚀 |",
  "<!-- block -->\n<script>hidden</script>\n$$x+y$$\nvisible",
  "<script>unclosed<style>inline</style>",
  "``x` and `x`` and **** and **line\nbreak**",
  "[^note] <HTTPS://example.com> <ReadAloudButton /> ~~한글~~",
  "```ts\nconst hidden = true;\n```\nafter",
  "\r\n\r\u2028\u2029",
];

describe("markdown speech whole-function parity", () => {
  it("matches both original functions on fixed and 800 seeded inputs", () => {
    const vectors = [...fixedVectors, ...randomMarkdown(800)];
    const options = { codeBlockSummary: (language: string | null) => `code:${language ?? "plain"}` };
    for (const text of vectors) {
      expect(cleanInlineMarkdown(text), `inline ${JSON.stringify(text)}`).toBe(originalCleanInlineMarkdown(text));
      expect(markdownToSpokenText(text, options), `block ${JSON.stringify(text)}`).toBe(
        originalMarkdownToSpokenText(text, options),
      );
    }
  });

  it("keeps the complete hostile-dollar pipeline linear by construction", () => {
    const input = "$".repeat(65_000) + "\u0001";
    expect(markdownToSpokenText(input)).toBe(originalMarkdownToSpokenText("$".repeat(64) + "\u0001"));
  });
});
