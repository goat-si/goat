// The text side of a bot answer read as a document or copied as a table, kept in step with web's
// W3-Chat (apps/web/src/bot-home/botChatText.ts): the same outline rule decides when an answer gets a
// document card, and a table copies as tab-separated cells the way the web copies a rendered one.
import type { Nodes, Table } from "mdast";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

export interface GoatBotDocumentOutline {
  readonly title: string;
  readonly sections: number;
  readonly tables: number;
}

const DOCUMENT_MIN_CHARS = 600;
const HEADING = /^\s{0,3}(#{1,6})\s+(.+?)\s*#*\s*$/;
const TABLE_DELIMITER = /^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/;

/** Markdown reduced to plain words on one line: heading, emphasis, code, link, quote and list marks go. */
function plainLine(markdown: string): string {
  return markdown
    .replace(/```[^\n]*\n?/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)/gm, "")
    .replace(/\*\*|__|~~|[*`]/g, "")
    .replace(/\|/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * A long answer with a title and sections (or a section and a table) reads as a document. The title
 * is a single top heading that opens the answer; otherwise the first heading names it.
 */
export function goatBotDocumentOutline(text: string): GoatBotDocumentOutline | null {
  if (text.trim().length < DOCUMENT_MIN_CHARS) return null;
  const headings: Array<{ level: number; text: string }> = [];
  let tables = 0;
  let fenced = false;
  for (const line of text.split("\n")) {
    if (/^\s{0,3}(```|~~~)/.test(line)) {
      fenced = !fenced;
      continue;
    }
    if (fenced) continue;
    const heading = HEADING.exec(line);
    if (heading?.[1] && heading[2]) headings.push({ level: heading[1].length, text: plainLine(heading[2]) });
    else if (line.includes("|") && TABLE_DELIMITER.test(line)) tables++;
  }
  const first = headings[0];
  if (!first) return null;
  const titled =
    headings.filter((h) => h.level <= first.level).length === 1 && text.trimStart().startsWith("#");
  const sections = titled ? headings.length - 1 : headings.length;
  if (sections < 1 || (sections < 2 && tables < 1)) return null;
  return { title: first.text || "Document", sections, tables };
}

/** "2 sections · 1 table", as the document card and its spoken value say it. */
export function goatBotDocumentSummary(outline: GoatBotDocumentOutline): string {
  const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
  const parts = [count(outline.sections, "section")];
  if (outline.tables > 0) parts.push(count(outline.tables, "table"));
  return parts.join(" · ");
}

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
