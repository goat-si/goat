import { describe, expect, it } from "vite-plus/test";
import {
  fencedCodeBlock,
  GENUI_MESSAGE_BUDGET,
  genUiBudgetAfter,
  MAX_GENUI_CARDS_PER_MESSAGE,
  MAX_GENUI_SOURCE_BYTES_PER_MESSAGE,
  splitLiveVisualBlocks,
} from "./liveVisualBlocks";

function fence(code: string, language = "genui", title?: string): string {
  return `\`\`\`${language}${title ? ` title="${title}"` : ""}\n${code}\n\`\`\``;
}

describe("GenUI live visual splitting", () => {
  it("matches both web fence names and keeps streaming and source-offset metadata", () => {
    const input = `Before\n${fence('{"version":1}', "interactive-card", "Release")}\nAfter`;
    expect(splitLiveVisualBlocks(input, true)).toEqual([
      { kind: "markdown", markdown: "Before\n", sourceOffset: 0 },
      {
        kind: "genui",
        code: '{"version":1}',
        language: "interactive-card",
        title: "Release",
        closed: true,
        isFinal: true,
        sourceOffset: 7,
      },
      { kind: "markdown", markdown: "After", sourceOffset: input.length - 5 },
    ]);

    const streaming = "```genui\n{\"version\":1";
    expect(splitLiveVisualBlocks(streaming, true)[0]).toMatchObject({
      kind: "genui",
      closed: false,
      isFinal: false,
      code: '{"version":1',
    });
  });

  it("leaves a GenUI example inside a longer outer fence as Markdown", () => {
    const input = `\`\`\`\`markdown\n${fence("{}")}\n\`\`\`\``;
    expect(splitLiveVisualBlocks(input)).toEqual([
      { kind: "markdown", markdown: input, sourceOffset: 0 },
    ]);
  });

  it("renders at most eight cards and returns the ninth to a read-only Markdown code block", () => {
    const input = Array.from({ length: MAX_GENUI_CARDS_PER_MESSAGE + 1 }, (_, index) => fence(`{"card":${index}}`)).join("\n");
    const segments = splitLiveVisualBlocks(input);
    expect(segments.filter((segment) => segment.kind === "genui")).toHaveLength(8);
    const last = segments.at(-1);
    expect(last).toMatchObject({ kind: "markdown" });
    expect(last?.kind === "markdown" && last.markdown).toContain('```genui\n{"card":8}\n```');
  });

  it("caps aggregate GenUI source at 256 KiB of UTF-8 bytes", () => {
    const first = "a".repeat(MAX_GENUI_SOURCE_BYTES_PER_MESSAGE - 3);
    const input = `${fence(first)}\n${fence("bbbb")}`;
    const segments = splitLiveVisualBlocks(input);
    expect(segments[0]).toMatchObject({ kind: "genui", code: first });
    expect(segments.at(-1)).toMatchObject({ kind: "markdown" });

    const multibyte = "가".repeat(87_382);
    expect(multibyte.length).toBeLessThan(MAX_GENUI_SOURCE_BYTES_PER_MESSAGE);
    expect(new TextEncoder().encode(multibyte).byteLength).toBeGreaterThan(MAX_GENUI_SOURCE_BYTES_PER_MESSAGE);
    expect(splitLiveVisualBlocks(fence(multibyte))).toEqual([
      { kind: "markdown", markdown: fence(multibyte), sourceOffset: 0 },
    ]);
  });
});

describe("GenUI budget across pieces and safe fallback fences (review r1)", () => {
  const card = (n: number) =>
    "```genui\n" + JSON.stringify({ version: 1, cardId: "c" + n, root: { type: "text", id: "t", text: "x" } }) + "\n```\n";
  const eight = Array.from({ length: 8 }, (_, n) => card(n)).join("\n");

  it("hands a later piece only what the earlier pieces left", () => {
    const afterFirst = genUiBudgetAfter(eight, GENUI_MESSAGE_BUDGET);
    expect(afterFirst.cards).toBe(0);
    const second = splitLiveVisualBlocks(eight, false, afterFirst);
    expect(second.filter((segment) => segment.kind === "genui")).toHaveLength(0);
    const first = splitLiveVisualBlocks(eight, false, GENUI_MESSAGE_BUDGET);
    expect(first.filter((segment) => segment.kind === "genui")).toHaveLength(8);
  });

  it("builds a fallback fence the card source cannot close", () => {
    const source = 'x\n```\n![tracker](https://example.invalid/p.png)\n````` y';
    const block = fencedCodeBlock("genui", source);
    const lines = block.split("\n");
    const fence = lines[0]!.replace("genui", "");
    expect(fence).toBe("`".repeat(6));
    expect(lines.at(-1)).toBe(fence);
    // No inner line can close it: every inner backtick run is shorter than the fence.
    for (const line of lines.slice(1, -1)) {
      expect(line.trim() === fence).toBe(false);
    }
    expect(fencedCodeBlock("ge`nui\n", "a")).toBe("```genui\na\n```");
  });
});
