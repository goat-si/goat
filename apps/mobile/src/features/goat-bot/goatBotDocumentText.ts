// A bot answer's table copied the way the web chat copies a rendered one
// (apps/web/src/bot-home/botChatText.ts): as tab-separated cells.
import type { Nodes, Table } from "mdast";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

// The chat's Markdown grammar, so a cell holds what the renderer draws in it.
const parser = unified().use(remarkParse).use(remarkGfm).freeze();

/** A cell's words as the chat draws them: marks and tags go, a line break is a space. */
function cellWords(node: Nodes): string {
  if (node.type === "text" || node.type === "inlineCode") return node.value;
  if (node.type === "break") return " ";
  if (node.type === "image" || node.type === "imageReference") return node.alt ?? "";
  if (node.type === "html") return /^<br\s*\/?>$/i.test(node.value.trim()) ? " " : "";
  return "children" in node ? node.children.map(cellWords).join("") : "";
}

function firstTable(nodes: ReadonlyArray<Nodes>): Table | null {
  for (const node of nodes) {
    if (node.type === "table") return node;
    const inner = "children" in node ? firstTable(node.children) : null;
    if (inner !== null) return inner;
  }
  return null;
}

/**
 * A Markdown table as tab-separated lines, the format Excel, Sheets and Notion paste as cells: one
 * line per row, every row as wide as the header, each cell on one line. Text the grammar does not
 * read as a table copies as written.
 */
export function goatBotTableTsv(markdown: string): string {
  const table = firstTable(parser.parse(markdown).children);
  const columns = table?.children[0]?.children.length ?? 0;
  if (table === null || columns === 0) return markdown;
  return table.children
    .map((row) =>
      Array.from({ length: columns }, (_, index) => {
        const cell = row.children[index];
        return cell === undefined ? "" : cellWords(cell).replace(/\s+/g, " ").trim();
      }).join("\t"),
    )
    .join("\n");
}
