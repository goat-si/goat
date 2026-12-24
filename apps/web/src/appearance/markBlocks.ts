import type { Element, Root, RootContent } from "hast";

const BLOCKS = new Set(["p", "li", "h1", "h2", "h3", "h4", "h5", "h6", "td", "th", "dd", "dt", "summary"]);

/**
 * Names the strongest mark (rank 1 first) a block holds on the block itself, as data-has-mark-rank, so a theme can draw
 * a margin bar, plate or band without :has(). Only the nearest block carries it: a list item, not the list around it.
 */
export function rehypeMarkBlocks() {
  return (tree: Root) => {
    const visit = (node: Root | RootContent, block: Element | null) => {
      if (!("children" in node)) return;
      const own = node.type === "element" && BLOCKS.has(node.tagName) ? node : block;
      const rank = node.type === "element" && node.tagName === "mark" ? node.properties.dataMarkRank : undefined;
      if (own && typeof rank === "string") {
        const known = own.properties.dataHasMarkRank;
        if (typeof known !== "string" || rank < known) own.properties.dataHasMarkRank = rank;
      }
      for (const child of node.children) visit(child as RootContent, own);
    };
    visit(tree, null);
  };
}
