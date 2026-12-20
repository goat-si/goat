import { describe, expect, it } from "vite-plus/test";

describe("one GenUI budget per reply across details folds (review r2)", () => {
  it("gives a fold after eight top-level cards no room, by the same split the renderer uses", async () => {
    const { splitAssistantMarkdownBlocks, spendAssistantMarkdownGenUi } = await import(
      "./assistantMarkdownGenUi"
    );
    const { GENUI_MESSAGE_BUDGET, splitLiveVisualBlocks } = await import("./liveVisualBlocks");
    const card = (n: number) =>
      "```genui\n" +
      JSON.stringify({ version: 1, cardId: "c" + n, root: { type: "text", id: "t", text: "x" } }) +
      "\n```\n";
    const eight = (from: number) => Array.from({ length: 8 }, (_, n) => card(from + n)).join("\n");
    const markdown = eight(0) + "\n<details>\n<summary>More</summary>\n\n" + eight(8) + "\n</details>\n";

    const { blocks, remaining } = splitAssistantMarkdownBlocks(markdown, false, GENUI_MESSAGE_BUDGET);
    expect(remaining.cards).toBe(0);
    const fold = blocks.find((block) => block.kind === "details");
    expect(fold).toBeDefined();
    if (fold?.kind !== "details") return;
    expect(fold.genUiBudget.cards).toBe(0);
    const inFold = splitAssistantMarkdownBlocks(fold.body, false, fold.genUiBudget).blocks
      .flatMap((block) => (block.kind === "details" ? [] : block.segments))
      .filter((segment) => segment.kind === "genui");
    expect(inFold).toHaveLength(0);
    const topLevel = blocks
      .flatMap((block) => (block.kind === "details" ? [] : block.segments))
      .filter((segment) => segment.kind === "genui");
    expect(topLevel).toHaveLength(8);
    expect(spendAssistantMarkdownGenUi(markdown, false, GENUI_MESSAGE_BUDGET).cards).toBe(0);
    expect(splitLiveVisualBlocks(eight(0), false, { cards: 0, bytes: 0 }).some((s) => s.kind === "genui")).toBe(false);
  });

  it("bounds counting through a hostile fold nesting without throwing, and keeps the cap", async () => {
    const { splitAssistantMarkdownBlocks, MAX_GENUI_FOLD_DEPTH } = await import("./assistantMarkdownGenUi");
    const { GENUI_MESSAGE_BUDGET } = await import("./liveVisualBlocks");
    const depth = 3_200;
    const nested =
      "<details>\n<summary>x</summary>\n\n".repeat(depth) + "deep" + "\n</details>\n".repeat(depth) + "\nafter";
    const { blocks, remaining } = splitAssistantMarkdownBlocks(nested, false, GENUI_MESSAGE_BUDGET);
    expect(blocks.length).toBeGreaterThan(0);
    expect(MAX_GENUI_FOLD_DEPTH).toBeLessThan(depth);
    // The count stopped at the bound: what follows the too-deep fold gets no cards.
    expect(remaining).toEqual({ cards: 0, bytes: 0 });
  });
});
