import { beforeEach, describe, expect, it } from "vite-plus/test";

import {
  MIN_STREAMING_CHUNK_CHARS,
  clearStreamingMarkdownChunksForTests,
  splitStreamingMarkdown,
  streamingMarkdownScannedCharsForTests,
} from "./streamingMarkdownChunks";

const paragraph = (index: number) =>
  `Paragraph ${index} ${"explains one more step of the change in plain words. ".repeat(8)}`.trim();

/** A ~40-block reply: paragraphs, headings, a list and fenced code. */
function longReply(): string {
  const blocks: string[] = [];
  for (let index = 0; index < 40; index += 1) {
    if (index % 10 === 3) blocks.push(`## Section ${index}`);
    else if (index % 10 === 6) blocks.push("- first item\n- second item\n\n- loose third item");
    else if (index % 10 === 8) blocks.push(`\`\`\`ts\nconst a = ${index};\n\nconst b = a + 1;\n\`\`\``);
    else blocks.push(paragraph(index));
  }
  return `${blocks.join("\n\n")}\n`;
}

function joined(chunks: ReturnType<typeof splitStreamingMarkdown>): string {
  return chunks.settled.join("") + chunks.tail;
}

beforeEach(() => {
  clearStreamingMarkdownChunksForTests();
});

describe("splitStreamingMarkdown", () => {
  it("settles append-only chunks and rescans only the tail across 50 streaming ticks", () => {
    const reply = longReply();
    const ticks = 50;
    let previous: ReturnType<typeof splitStreamingMarkdown> | null = null;
    let wholeDocumentChars = 0;
    let maxTail = 0;
    for (let tick = 1; tick <= ticks; tick += 1) {
      const text = reply.slice(0, Math.ceil((reply.length * tick) / ticks));
      wholeDocumentChars += text.length;
      const chunks = splitStreamingMarkdown(text);
      expect(joined(chunks)).toBe(text);
      if (previous !== null) {
        // Settled chunks never change once cut, and an unchanged list is the same array.
        expect(chunks.settled.slice(0, previous.settled.length)).toEqual(previous.settled);
        if (chunks.settled.length === previous.settled.length) {
          expect(chunks.settled).toBe(previous.settled);
        }
      }
      maxTail = Math.max(maxTail, chunks.tail.length);
      previous = chunks;
    }
    expect(previous!.settled.length).toBeGreaterThanOrEqual(5);
    for (const chunk of previous!.settled) {
      expect(chunk.length).toBeGreaterThanOrEqual(MIN_STREAMING_CHUNK_CHARS);
    }
    const scanned = streamingMarkdownScannedCharsForTests();
    // Before: every tick handed the whole reply to the parsers; now only the tail is scanned again.
    expect(scanned).toBeLessThan(wholeDocumentChars / 4);
    expect(maxTail).toBeLessThan(MIN_STREAMING_CHUNK_CHARS + 1_200);
    console.info(
      "streaming-markdown metrics",
      JSON.stringify({
        replyChars: reply.length,
        ticks,
        wholeDocumentCharsBefore: wholeDocumentChars,
        scannedCharsAfter: scanned,
        settledChunks: previous!.settled.length,
        maxTailChars: maxTail,
      }),
    );
  });

  it("never cuts inside a fence, math block, fold, raw HTML, insight or list", () => {
    const filler = `${paragraph(0)}\n\n${paragraph(1)}\n\n${paragraph(2)}\n\n${paragraph(3)}\n\n`;
    const cases = [
      "```\nline\n\nOutside looking line\n\nMore\n```\nAfter\n",
      "~~~~md\n```\n\nStill inside\n~~~~\nAfter\n",
      "$$\nx = 1\n\nStill math\n$$\nAfter\n",
      "<details>\n<summary>More</summary>\n\nInside the fold\n\n</details>\nAfter\n",
      "<pre>\nraw\n\nStill raw\n</pre>\nAfter\n",
      "<!--\nnote\n\nStill a comment\n-->\nAfter\n",
      "`★ Insight ─────────────`\nPoint one\n\nPoint two\n`─────────────`\nAfter\n",
      ":::note{title=x}\nInside\n\nStill inside\n:::\nAfter\n",
      "1. one\n\n2. two\n\n3. three\nAfter\n",
    ];
    for (const block of cases) {
      clearStreamingMarkdownChunksForTests();
      const text = `${filler}${block}`;
      const chunks = splitStreamingMarkdown(text);
      expect(joined(chunks)).toBe(text);
      // The only cut allowed is before the block (the filler alone is long enough to settle).
      for (const chunk of chunks.settled) {
        expect(block.startsWith(chunk) || filler.includes(chunk)).toBe(true);
      }
      expect(chunks.tail.startsWith(block.slice(0, 3)) || chunks.tail.includes(block)).toBe(true);
    }
  });

  it("keeps the live bracket display together even past the chunk threshold", () => {
    const math = "\\[\n" + "a+".repeat(800) + "\n\nb\n";
    expect(splitStreamingMarkdown(math).tail).toBe(math);
    expect(splitStreamingMarkdown(math + "\\]\n\nnext\n").tail).toBe("next\n");
  });

  it("keeps a reply with footnotes as one document", () => {
    const text = `${paragraph(0)}[^1]\n\n${paragraph(1)}\n\n${paragraph(2)}\n\n${paragraph(3)}\n\n[^1]: Note\n`;
    expect(splitStreamingMarkdown(text)).toEqual({ settled: [], settledLength: 0, tail: text });
  });

  it("leaves the last, still streaming line in the tail", () => {
    const text = `${paragraph(0)}\n\n${paragraph(1)}\n\n${paragraph(2)}\n\n${paragraph(3)}\n\nNext para`;
    const chunks = splitStreamingMarkdown(text);
    expect(chunks.tail.endsWith("Next para")).toBe(true);
    expect(joined(chunks)).toBe(text);
  });
});
