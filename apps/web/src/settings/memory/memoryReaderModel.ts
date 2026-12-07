// Read-mode view of a memory page. The host keeps machine metadata in the Markdown file itself:
// a leading YAML frontmatter block and `<!-- fact:… -->` / `<!-- mem:… -->` / `<!-- e:… -->` comments
// above bullets. Read mode hides that metadata and shows observed date and source as small badges.
// Read mode only changes what is displayed: Edit mode always gets the raw file content.
import type { ListItem, Nodes, Parent, Root, RootContent } from "mdast";

export interface MemoryFrontmatter {
  /** Top-level `key: value` pairs from the leading YAML block (nested values are skipped). */
  readonly fields: ReadonlyMap<string, string>;
}

export interface MemoryReadView {
  /** Markdown to render: the file without its leading frontmatter block. */
  readonly body: string;
  readonly frontmatter: MemoryFrontmatter | null;
  /** Frontmatter `title:` or `name:`, trimmed; null when neither is set. */
  readonly title: string | null;
}

export interface MemoryFactMeta {
  readonly observed: string | null;
  readonly source: string | null;
  readonly superseded: string | null;
}

/** Splits a leading `---` YAML block off `content`; returns null when the file has none. */
export function splitMemoryFrontmatter(content: string): {
  readonly frontmatter: MemoryFrontmatter;
  readonly rest: string;
} | null {
  const normalized = content.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n");
  const lines = normalized.split("\n");
  if ((lines[0] ?? "").trimEnd() !== "---") return null;
  let end = -1;
  for (let index = 1; index < lines.length; index++) {
    const trimmed = (lines[index] ?? "").trimEnd();
    if (trimmed === "---" || trimmed === "...") {
      end = index;
      break;
    }
  }
  if (end < 0) return null;
  const fields = new Map<string, string>();
  for (const line of lines.slice(1, end)) {
    const match = /^([A-Za-z_][\w-]*):\s*(.*)$/.exec(line);
    if (!match) continue;
    const key = match[1] ?? "";
    const value = unquoteYamlScalar((match[2] ?? "").trim());
    if (key.length > 0 && value.length > 0 && !fields.has(key)) fields.set(key, value);
  }
  return { frontmatter: { fields }, rest: lines.slice(end + 1).join("\n") };
}

function unquoteYamlScalar(value: string): string {
  if (value.length >= 2) {
    const first = value[0];
    const last = value[value.length - 1];
    if ((first === '"' && last === '"') || (first === "'" && last === "'")) {
      return value.slice(1, -1).trim();
    }
  }
  return value;
}

/** Read-mode body and title for a memory page. */
export function prepareMemoryReadView(content: string): MemoryReadView {
  const split = splitMemoryFrontmatter(content);
  const body = split ? split.rest.replace(/^\s*\n/, "") : content.replace(/^\uFEFF/, "");
  const fields = split?.frontmatter.fields;
  const title = (fields?.get("title") ?? fields?.get("name") ?? "").trim();
  return {
    body,
    frontmatter: split?.frontmatter ?? null,
    title: title.length > 0 ? title : null,
  };
}

/**
 * Drops a leading `# Heading` from `body` when it repeats `title`, so the reader header and the
 * page do not show the same words twice.
 */
export function dropLeadingTitleHeading(body: string, title: string | null): string {
  if (title === null) return body;
  const match = /^\s*#[ \t]+(.+?)[ \t]*#*[ \t]*(?:\n|$)/.exec(body);
  if (!match) return body;
  const heading = (match[1] ?? "").trim();
  if (heading.localeCompare(title.trim(), undefined, { sensitivity: "accent" }) !== 0) return body;
  return body.slice(match[0].length).replace(/^\s*\n/, "");
}

const COMMENT_ONLY = /^\s*(?:<!--[\s\S]*?-->\s*)+$/;
const COMMENT = /<!--([\s\S]*?)-->/g;

/**
 * Reads `observed:`, `src:` and `superseded:` from host metadata comments. Returns null when the
 * text holds no comment with any of them (plain notes such as `<!-- TODO -->` carry no badge).
 */
export function parseMemoryFactMeta(commentText: string): MemoryFactMeta | null {
  let observed: string | null = null;
  let source: string | null = null;
  let superseded: string | null = null;
  for (const match of commentText.matchAll(COMMENT)) {
    for (const token of (match[1] ?? "").trim().split(/\s+/)) {
      const colon = token.indexOf(":");
      if (colon <= 0 || colon === token.length - 1) continue;
      const key = token.slice(0, colon).toLowerCase();
      const value = token.slice(colon + 1);
      if (key === "observed") observed ??= value;
      else if (key === "src" || key === "source") source ??= value;
      else if (key === "superseded") superseded ??= value;
    }
  }
  if (observed === null && source === null && superseded === null) return null;
  return { observed, source, superseded };
}

/** Removes every HTML comment from one line of text (fact lines shown outside the Markdown body). */
export function stripInlineComments(line: string): string {
  return line.replace(COMMENT, " ").replace(/\s{2,}/g, " ").trim();
}

/** hast property names the reader's `li` renderer reads back (React props `data-memory-fact-*`). */
export const FACT_META_PROPERTIES = {
  observed: "data-memory-fact-observed",
  source: "data-memory-fact-source",
  superseded: "data-memory-fact-superseded",
} as const;

function attachMeta(item: ListItem, meta: MemoryFactMeta): void {
  const props: Record<string, string> = {};
  if (meta.observed !== null) props[FACT_META_PROPERTIES.observed] = meta.observed;
  if (meta.source !== null) props[FACT_META_PROPERTIES.source] = meta.source;
  if (meta.superseded !== null) props[FACT_META_PROPERTIES.superseded] = meta.superseded;
  item.data = { ...item.data, hProperties: { ...item.data?.hProperties, ...props } };
}

function isEmptyParagraph(node: Nodes): boolean {
  return (
    node.type === "paragraph" &&
    node.children.every((child) => child.type === "text" && child.value.trim().length === 0)
  );
}

function hideComments(parent: Parent, enclosingItem: ListItem | null): void {
  const kept: RootContent[] = [];
  let pending: MemoryFactMeta | null = null;
  for (const child of parent.children) {
    if (child.type === "html" && COMMENT_ONLY.test(child.value)) {
      const meta = parseMemoryFactMeta(child.value);
      if (meta !== null) {
        // An inline comment inside a bullet describes that bullet; a block comment the next one.
        if (enclosingItem !== null && parent.type === "paragraph") attachMeta(enclosingItem, meta);
        else pending = meta;
      }
      continue;
    }
    if (pending !== null) {
      const first = child.type === "list" ? child.children[0] : undefined;
      if (first !== undefined) attachMeta(first, pending);
      pending = null;
    }
    if ("children" in child) hideComments(child, child.type === "listItem" ? child : enclosingItem);
    if (isEmptyParagraph(child)) continue;
    kept.push(child);
  }
  parent.children = kept;
}

/**
 * remark plugin for Read mode: removes HTML comments (Markdown never displays them) and moves
 * host metadata from a comment onto the bullet it describes as `data-memory-fact-*` properties.
 * Works on the parsed tree, so comment-like text inside code spans and code blocks is untouched.
 */
export function remarkMemoryMetadata() {
  return (tree: Root) => {
    hideComments(tree, null);
  };
}
