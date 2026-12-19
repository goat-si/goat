// Markdown <-> TipTap 3 codec for the Settings > Memory Live WYSIWYG editor.
// Zero external deps. Raw HTML is escaped to text, and image syntax stays literal text (nothing loads).
// Memory pages carry host metadata the editor must keep: a leading YAML frontmatter block (shown as a
// "frontmatter" code block) and <!-- fact:/mem:/e: --> comments directly above their bullets.
// createMarkdownSourceMap + serializeEditorMarkdown write every block the person did not change back
// byte for byte, so editing one line never rewrites the rest of the file.
import type { JSONContent } from "@tiptap/core";
import {
  matchMemoryHeading,
  matchMemoryListItem,
  replaceMemoryImages,
} from "./memoryMarkdownLinear.ts";

/** Code block language that marks the file's leading YAML frontmatter inside the editor. */
export const FRONTMATTER_LANGUAGE = "frontmatter";

function escapeHtml(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function renderInlineMarkdownToHtml(raw: string): string {
  // Extract inline code spans and image syntax first so formatting tokens inside them stay literal.
  // Images stay as their Markdown source text: the editor never loads a remote URL, and saving keeps it.
  const placeholders: string[] = [];
  const hold = (htmlText: string) => {
    const idx = placeholders.length;
    placeholders.push(htmlText);
    return `\u0000HOLD${idx}\u0000`;
  };
  let text = raw.replace(/`([^`\n]+)`/g, (_match, code: string) => hold(`<code>${escapeHtml(code)}</code>`));
  text = replaceMemoryImages(text, ({ full }) => hold(escapeHtml(full)));

  text = escapeHtml(text);

  // Bold (**text** or __text__), strikethrough (~~text~~), italic (*text* or _text_)
  text = text.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  text = text.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
  text = text.replace(/~~([^~\n]+)~~/g, "<s>$1</s>");
  text = text.replace(/(^|[^\w*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");
  text = text.replace(/(^|[^\w_])_([^_\n]+)_(?!_)/g, "$1<em>$2</em>");

  text = text.replace(/\u0000HOLD(\d+)\u0000/g, (_match, idxStr: string) => placeholders[Number(idxStr)] ?? "");
  return text;
}

interface ListFrame {
  readonly kind: "ul" | "ol";
  readonly indent: number;
}

/** One top-level editor block and the inclusive source line range it came from. */
interface SourceBlock {
  readonly html: string;
  readonly start: number;
  readonly end: number;
}

function parseSourceBlocks(lines: readonly string[], allowFrontmatter: boolean): SourceBlock[] {
  const blocks: SourceBlock[] = [];
  let i = 0;

  if (allowFrontmatter && (lines[0] ?? "").trimEnd() === "---") {
    let close = -1;
    for (let index = 1; index < lines.length; index++) {
      const trimmed = (lines[index] ?? "").trimEnd();
      if (trimmed === "---" || trimmed === "...") {
        close = index;
        break;
      }
    }
    if (close > 0) {
      const body = escapeHtml(lines.slice(1, close).join("\n"));
      blocks.push({
        html: `<pre><code class="language-${FRONTMATTER_LANGUAGE}">${body}</code></pre>`,
        start: 0,
        end: close,
      });
      i = close + 1;
    }
  }

  while (i < lines.length) {
    const line = lines[i] ?? "";
    const start = i;

    // Skip blank lines
    if (line.trim().length === 0) {
      i += 1;
      continue;
    }

    // Fenced code block
    const fenceMatch = /^```([^\s`]*)\s*$/.exec(line.trimStart());
    if (fenceMatch) {
      const lang = (fenceMatch[1] ?? "").trim();
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !/^```\s*$/.test((lines[i] ?? "").trimStart())) {
        codeLines.push(lines[i] ?? "");
        i += 1;
      }
      if (i < lines.length) i += 1; // consume closing fence
      const classAttr = lang ? ` class="language-${escapeHtml(lang)}"` : "";
      blocks.push({ html: `<pre><code${classAttr}>${escapeHtml(codeLines.join("\n"))}</code></pre>`, start, end: i - 1 });
      continue;
    }

    // ATX heading
    const headingMatch = matchMemoryHeading(line);
    if (headingMatch) {
      const level = headingMatch.captures[0]?.length ?? 1;
      const body = headingMatch.captures[1] ?? "";
      blocks.push({ html: `<h${level}>${renderInlineMarkdownToHtml(body)}</h${level}>`, start, end: i });
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(line)) {
      blocks.push({ html: "<hr>", start, end: i });
      i += 1;
      continue;
    }

    // Blockquote
    if (/^\s*>\s?/.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        quoteLines.push((lines[i] ?? "").replace(/^\s*>\s?/, ""));
        i += 1;
      }
      const inner = parseSourceBlocks(quoteLines, false).map((block) => block.html).join("") || "<p></p>";
      blocks.push({ html: `<blockquote>${inner}</blockquote>`, start, end: i - 1 });
      continue;
    }

    // Unordered / Ordered list (supports nested lists via 2-space indentation)
    if (matchMemoryListItem(line)) {
      const stack: ListFrame[] = [];
      const out: string[] = [];
      while (i < lines.length) {
        const current = lines[i] ?? "";
        const m = matchMemoryListItem(current);
        if (!m) break;
        const indent = m.captures[0]?.length ?? 0;
        const kind: "ul" | "ol" = m.captures[1] ? "ul" : "ol";
        const root = stack[0];
        // A switch between bullet and number at the top level starts a new top-level block.
        if (root && indent <= root.indent && root.kind !== kind) break;
        const content = m.captures[3] ?? "";

        while (true) {
          const top = stack.at(-1);
          if (!top || indent >= top.indent) break;
          stack.pop();
          out.push(`</li></${top.kind}>`);
        }

        const top = stack.at(-1);
        const startNumber = kind === "ol" ? Number(m.captures[2] ?? "1") : 1;
        const startAttr = Number.isSafeInteger(startNumber) && startNumber !== 1 ? ` start="${startNumber}"` : "";
        if (!top) {
          stack.push({ kind, indent });
          out.push(`<${kind}${startAttr}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (indent > top.indent) {
          stack.push({ kind, indent });
          out.push(`<${kind}${startAttr}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (top.kind !== kind) {
          stack.pop();
          out.push(`</li></${top.kind}>`);
          stack.push({ kind, indent });
          out.push(`<${kind}${startAttr}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else {
          out.push(`</li><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        }
        i += 1;
      }
      while (stack.length > 0) {
        const closed = stack.pop();
        if (closed) out.push(`</li></${closed.kind}>`);
      }
      blocks.push({ html: out.join(""), start, end: i - 1 });
      continue;
    }

    // Paragraph (collect contiguous plain text lines until blank line or new block syntax)
    const paraLines: string[] = [line];
    i += 1;
    while (i < lines.length) {
      const next = lines[i] ?? "";
      if (
        next.trim().length === 0 ||
        /^```/.test(next.trimStart()) ||
        /^#{1,6}\s+/.test(next) ||
        /^\s*(?:---+|\*\*\*+|___+)\s*$/.test(next) ||
        /^\s*>\s?/.test(next) ||
        matchMemoryListItem(next)
      ) {
        break;
      }
      paraLines.push(next);
      i += 1;
    }
    blocks.push({ html: `<p>${paraLines.map(renderInlineMarkdownToHtml).join("<br>")}</p>`, start, end: i - 1 });
  }

  return blocks;
}

function sourceLines(markdown: string): string[] {
  return markdown.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n").split("\n");
}

/** Convert Markdown text into clean semantic HTML for TipTap StarterKit. */
export function markdownToEditorHtml(markdown: string): string {
  if (markdown.trim().length === 0) return "<p></p>";
  const html = parseSourceBlocks(sourceLines(markdown), true).map((block) => block.html).join("");
  return html.length > 0 ? html : "<p></p>";
}

function serializeInline(nodes: ReadonlyArray<JSONContent> | undefined): string {
  if (!nodes || nodes.length === 0) return "";
  return nodes
    .map((node) => {
      if (node.type === "hardBreak") return "\n";
      if (node.type !== "text") return serializeInline(node.content);
      let text = node.text ?? "";
      const marks = node.marks ?? [];
      const hasCode = marks.some((m) => m.type === "code");
      if (hasCode) {
        text = `\`${text}\``;
      }
      if (marks.some((m) => m.type === "strike")) {
        text = `~~${text}~~`;
      }
      if (marks.some((m) => m.type === "italic")) {
        text = `*${text}*`;
      }
      if (marks.some((m) => m.type === "bold")) {
        text = `**${text}**`;
      }
      return text;
    })
    .join("");
}

function serializeListItem(item: JSONContent, prefix: string, indent: string): string {
  const children = item.content ?? [];
  if (children.length === 0) return `${indent}${prefix}`;
  const lines: string[] = [];
  children.forEach((child, idx) => {
    if (child.type === "paragraph") {
      const text = serializeInline(child.content);
      lines.push(idx === 0 ? `${indent}${prefix}${text}` : `${indent}  ${text}`);
    } else if (child.type === "bulletList" || child.type === "orderedList") {
      lines.push(serializeBlock(child, `${indent}  `));
    } else {
      const rendered = serializeBlock(child, `${indent}  `);
      lines.push(idx === 0 ? `${indent}${prefix}${rendered.trimStart()}` : rendered);
    }
  });
  return lines.join("\n");
}

function serializeBlock(node: JSONContent, indent = ""): string {
  switch (node.type) {
    case "heading": {
      const rawLevel = typeof node.attrs?.level === "number" ? node.attrs.level : 1;
      const level = Math.min(6, Math.max(1, rawLevel));
      return `${indent}${"#".repeat(level)} ${serializeInline(node.content)}`;
    }
    case "paragraph":
      return `${indent}${serializeInline(node.content)}`;
    case "bulletList":
      return (node.content ?? []).map((item) => serializeListItem(item, "- ", indent)).join("\n");
    case "orderedList": {
      const start = typeof node.attrs?.start === "number" ? node.attrs.start : 1;
      return (node.content ?? [])
        .map((item, idx) => serializeListItem(item, `${start + idx}. `, indent))
        .join("\n");
    }
    case "blockquote": {
      const inner = (node.content ?? []).map((child) => serializeBlock(child)).join("\n\n");
      return inner
        .split("\n")
        .map((line) => `${indent}> ${line}`)
        .join("\n");
    }
    case "codeBlock": {
      const lang = typeof node.attrs?.language === "string" ? node.attrs.language.trim() : "";
      const body = (node.content ?? []).map((c) => c.text ?? "").join("");
      if (lang === FRONTMATTER_LANGUAGE && indent === "") {
        return body.length > 0 ? `---\n${body}\n---` : "---\n---";
      }
      return `${indent}\`\`\`${lang}\n${body}\n${indent}\`\`\``;
    }
    case "horizontalRule":
      return `${indent}---`;
    default:
      return (node.content ?? []).map((child) => serializeBlock(child, indent)).join("\n\n");
  }
}


const COMMENT_LINE = /^\s*<!--.*-->\s*$/;

function isCommentOnly(block: string): boolean {
  return block.length > 0 && block.split("\n").every((line) => COMMENT_LINE.test(line));
}

/**
 * Text between two serialized blocks. Host metadata comments sit directly above the bullet (or
 * heading line) they describe, so a comment-only block joins a following list without a blank line,
 * and a heading joins a following comment the same way.
 */
function blockSeparator(previous: string, next: string): string {
  if (isCommentOnly(previous) && (matchMemoryListItem(next.split("\n")[0] ?? "") || isCommentOnly(next))) {
    return "\n";
  }
  if (/^#{1,6} [^\n]*$/.test(previous) && isCommentOnly(next)) return "\n";
  return "\n\n";
}

/**
 * Top-level nodes that carry content. StarterKit keeps an empty paragraph at the end of the
 * document (TrailingNode); it is editor chrome and never part of the file.
 */
function contentNodes(doc: JSONContent): JSONContent[] {
  const nodes = [...(doc.content ?? [])];
  while (nodes.length > 0) {
    const last = nodes.at(-1);
    if (last?.type !== "paragraph" || (last.content ?? []).length > 0) break;
    nodes.pop();
  }
  return nodes;
}

function serializeTopLevelBlocks(doc: JSONContent): string[] {
  return contentNodes(doc)
    .map((block) => serializeBlock(block))
    .filter((block, idx, arr) => !(arr.length === 1 && idx === 0 && block === ""));
}

/** Serialize a TipTap JSON document back into clean, canonical Markdown. */
export function tiptapDocToMarkdown(doc: JSONContent): string {
  const blocks = serializeTopLevelBlocks(doc);
  if (blocks.length === 0) return "";
  let out = blocks[0] ?? "";
  for (let idx = 1; idx < blocks.length; idx++) {
    out += blockSeparator(blocks[idx - 1] ?? "", blocks[idx] ?? "") + (blocks[idx] ?? "");
  }
  return `${out}\n`;
}

interface SourceMapBlock {
  /** The block's exact source lines. */
  readonly raw: string;
  /** What the editor would write for the block as loaded. */
  readonly canonical: string;
  readonly nodeType: string;
  /** For a list whose items line up with the editor's: its items' source, nested lists included. */
  readonly list: SourceList | null;
}

/** One list item as it appears in the file, next to the comparison forms of its editor node. */
interface SourceItem {
  /** The item's lines, nested items included. */
  readonly raw: string;
  /** The item's first line (marker, number and indentation as written). */
  readonly head: string;
  /** The item's own text as the editor writes it (no marker, no nested lists). */
  readonly headText: string;
  /** The whole item as the editor writes it with a "- " marker (numbers ignored). */
  readonly canonical: string;
  /** Its nested lists, in order; empty when they did not line up with the editor's. */
  readonly children: readonly (SourceList | null)[];
}

interface SourceList {
  readonly items: readonly SourceItem[];
  /** Leading whitespace of the list's items. */
  readonly indent: string;
  /** Bullet character of the list's first item ("-" for ordered lists). */
  readonly marker: string;
}

const LIST_TYPES: ReadonlySet<string> = new Set(["bulletList", "orderedList"]);

/** A list item in a form that ignores its number, so renumbering does not count as an edit. */
function itemComparisonForm(item: JSONContent): string {
  return serializeListItem(item, "- ", "");
}

function leadingIndent(line: string): number {
  return /^\s*/.exec(line)?.[0].length ?? 0;
}

function firstParagraphText(item: JSONContent): string {
  const first = item.content?.[0];
  return first?.type === "paragraph" ? serializeInline(first.content) : "";
}

/**
 * Builds the source tree of the list in lines[from..to] (every line is a list item line, as the
 * parser only lets item lines into a list block) next to its editor node. Returns null when the
 * items do not line up one to one, so the caller writes that list in canonical form.
 */
function buildSourceList(lines: readonly string[], from: number, to: number, node: JSONContent): SourceList | null {
  const levelIndent = leadingIndent(lines[from] ?? "");
  const starts: number[] = [];
  for (let index = from; index <= to; index++) {
    if (leadingIndent(lines[index] ?? "") <= levelIndent) starts.push(index);
  }
  const itemNodes = node.content ?? [];
  if (starts.length === 0 || starts.length !== itemNodes.length) return null;
  const items = starts.map((start, idx): SourceItem => {
    const end = (starts[idx + 1] ?? to + 1) - 1;
    const itemNode = itemNodes[idx] ?? {};
    const childNodes = (itemNode.content ?? []).filter((child) => LIST_TYPES.has(child.type ?? ""));
    const childRanges = splitChildLists(lines, start + 1, end);
    const children =
      childRanges.length === childNodes.length
        ? childRanges.map((range, childIdx) => buildSourceList(lines, range.from, range.to, childNodes[childIdx] ?? {}))
        : [];
    return {
      raw: lines.slice(start, end + 1).join("\n"),
      head: lines[start] ?? "",
      headText: firstParagraphText(itemNode),
      canonical: itemComparisonForm(itemNode),
      children,
    };
  });
  const first = lines[from] ?? "";
  return {
    items,
    indent: /^\s*/.exec(first)?.[0] ?? "",
    marker: /^\s*([-*+])\s/.exec(first)?.[1] ?? "-",
  };
}

/** Splits an item's nested lines into its nested lists (a bullet/number switch starts a new one). */
function splitChildLists(lines: readonly string[], from: number, to: number): { from: number; to: number }[] {
  if (from > to) return [];
  const levelIndent = leadingIndent(lines[from] ?? "");
  const ranges: { from: number; to: number }[] = [];
  let kind: "ul" | "ol" | null = null;
  for (let index = from; index <= to; index++) {
    const line = lines[index] ?? "";
    const m = matchMemoryListItem(line);
    if (!m || leadingIndent(line) > levelIndent) continue;
    const lineKind = m.captures[1] ? "ul" : "ol";
    if (kind !== lineKind) ranges.push({ from: index, to: index });
    kind = lineKind;
  }
  return ranges.map((range, idx) => ({ from: range.from, to: (ranges[idx + 1]?.from ?? to + 1) - 1 }));
}

/** What the editor needs to write unchanged blocks of a file back exactly as they were. */
export interface MarkdownSourceMap {
  readonly original: string;
  readonly initialJson: string;
  /** Null when the editor's blocks could not be matched one to one with the source. */
  readonly blocks: readonly SourceMapBlock[] | null;
  /** gaps[i]: the exact text between block i and block i + 1. */
  readonly gaps: readonly string[];
  readonly lead: string;
  readonly trail: string;
  readonly bom: boolean;
  readonly crlf: boolean;
}

/** Records `original` block by block next to the TipTap document the editor built from it. */
export function createMarkdownSourceMap(original: string, initialDoc: JSONContent): MarkdownSourceMap {
  const lines = sourceLines(original);
  const parsed = original.trim().length === 0 ? [] : parseSourceBlocks(lines, true);
  const nodes = contentNodes(initialDoc);
  const base = {
    original,
    initialJson: JSON.stringify(nodes),
    bom: original.startsWith("\uFEFF"),
    crlf: original.includes("\r\n"),
  };
  if (parsed.length === 0 || parsed.length !== nodes.length) {
    return { ...base, blocks: null, gaps: [], lead: "", trail: "" };
  }
  const joinLines = (from: number, to: number) => lines.slice(from, to + 1).join("\n");
  const blocks = parsed.map((block, idx): SourceMapBlock => {
    const node = nodes[idx] ?? {};
    const nodeType = node.type ?? "";
    const list = LIST_TYPES.has(nodeType) ? buildSourceList(lines, block.start, block.end, node) : null;
    return { raw: joinLines(block.start, block.end), canonical: serializeBlock(node), nodeType, list };
  });
  const gaps = parsed.slice(1).map((block, idx) => {
    const previousEnd = parsed[idx]?.end ?? 0;
    return `\n${lines.slice(previousEnd + 1, block.start).map((line) => `${line}\n`).join("")}`;
  });
  const first = parsed[0]?.start ?? 0;
  const last = parsed.at(-1)?.end ?? lines.length - 1;
  return {
    ...base,
    blocks,
    gaps,
    lead: lines.slice(0, first).map((line) => `${line}\n`).join(""),
    trail: last < lines.length - 1 ? `\n${lines.slice(last + 1).join("\n")}` : "",
  };
}

const MAX_ALIGN_CELLS = 250_000;

/** For each entry of `next`, the index of the equal entry of `previous` it keeps (LCS), or null. */
function alignBlocks(previous: readonly string[], next: readonly string[]): (number | null)[] {
  const result: (number | null)[] = next.map(() => null);
  let head = 0;
  while (head < previous.length && head < next.length && previous[head] === next[head]) {
    result[head] = head;
    head += 1;
  }
  let tail = 0;
  while (
    tail < previous.length - head &&
    tail < next.length - head &&
    previous[previous.length - 1 - tail] === next[next.length - 1 - tail]
  ) {
    result[next.length - 1 - tail] = previous.length - 1 - tail;
    tail += 1;
  }
  const a = previous.slice(head, previous.length - tail);
  const b = next.slice(head, next.length - tail);
  if (a.length === 0 || b.length === 0 || a.length * b.length > MAX_ALIGN_CELLS) return result;
  const width = b.length + 1;
  const table = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      table[i * width + j] =
        a[i] === b[j]
          ? (table[(i + 1) * width + j + 1] ?? 0) + 1
          : Math.max(table[(i + 1) * width + j] ?? 0, table[i * width + j + 1] ?? 0);
    }
  }
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      result[head + j] = head + i;
      i += 1;
      j += 1;
    } else if ((table[(i + 1) * width + j] ?? 0) >= (table[i * width + j + 1] ?? 0)) {
      i += 1;
    } else {
      j += 1;
    }
  }
  return result;
}

/**
 * Markdown for the editor's current document. Unchanged documents return the original text; blocks
 * that still match a block of the original keep its exact source and spacing; only blocks the
 * person changed or added are written in canonical form.
 */
export function serializeEditorMarkdown(doc: JSONContent, map: MarkdownSourceMap | null): string {
  if (map === null) return tiptapDocToMarkdown(doc);
  if (JSON.stringify(contentNodes(doc)) === map.initialJson) return map.original;
  const blocks = map.blocks;
  if (blocks === null) return tiptapDocToMarkdown(doc);
  const next = serializeTopLevelBlocks(doc);
  if (next.length === 0) return "";
  const nodes = contentNodes(doc);
  const matches = alignBlocks(
    blocks.map((block) => block.canonical),
    next,
  );
  // An edited list pairs with the unmatched source list of the same kind between the same
  // neighbours, so its unchanged items keep their source (markers, numbers, nested lines).
  const pieces = [...next];
  const sourceIndex = [...matches];
  const used = new Set(matches.filter((match): match is number => match !== null));
  for (let idx = 0; idx < next.length; idx++) {
    const match = matches[idx] ?? null;
    if (match !== null) {
      pieces[idx] = blocks[match]?.raw ?? next[idx] ?? "";
      continue;
    }
    const node = nodes[idx];
    if (!node || !LIST_TYPES.has(node.type ?? "")) continue;
    const previousSource = sourceIndex.slice(0, idx).findLast((value) => value !== null) ?? -1;
    const nextSource = matches.slice(idx + 1).find((value) => value !== null) ?? blocks.length;
    for (let candidate = previousSource + 1; candidate < nextSource; candidate++) {
      const block = blocks[candidate];
      if (used.has(candidate) || !block || block.nodeType !== node.type || block.list === null) continue;
      used.add(candidate);
      sourceIndex[idx] = candidate;
      pieces[idx] = mergeList(node, block.list, "");
      break;
    }
  }
  const parts: string[] = [];
  for (let idx = 0; idx < next.length; idx++) {
    const source = sourceIndex[idx] ?? null;
    const piece = pieces[idx] ?? "";
    if (idx === 0) {
      parts.push((source === 0 ? map.lead : "") + piece);
      continue;
    }
    const previousSource = sourceIndex[idx - 1] ?? null;
    const separator =
      previousSource !== null && source === previousSource + 1
        ? (map.gaps[previousSource] ?? "\n\n")
        : blockSeparator(pieces[idx - 1] ?? "", piece);
    parts.push(separator, piece);
  }
  const lastSource = sourceIndex[next.length - 1] ?? null;
  parts.push(lastSource !== null && lastSource === blocks.length - 1 ? map.trail : "\n");
  let out = parts.join("");
  if (map.crlf) out = out.replace(/\r?\n/g, "\r\n");
  return map.bom ? `\uFEFF${out}` : out;
}

/**
 * An edited list: unchanged items keep their exact source (nested lines included); an edited item
 * keeps its own marker or number and its head line when only nested items changed, and its nested
 * lists are merged the same way. Items with no source counterpart are written fresh.
 */
function mergeList(node: JSONContent, source: SourceList | null, indent: string): string {
  if (source === null) return serializeBlock(node, indent);
  const items = node.content ?? [];
  const matches = alignBlocks(
    source.items.map((item) => item.canonical),
    items.map(itemComparisonForm),
  );
  const ordered = node.type === "orderedList";
  const start = typeof node.attrs?.start === "number" ? node.attrs.start : 1;
  const sourceIndex = [...matches];
  const used = new Set(matches.filter((match): match is number => match !== null));
  return items
    .map((item, idx) => {
      const match = matches[idx] ?? null;
      if (match !== null) return source.items[match]?.raw ?? "";
      // Pair with the unused source item between the same matched neighbours, if any.
      const previous = sourceIndex.slice(0, idx).findLast((value) => value !== null) ?? -1;
      const following = matches.slice(idx + 1).find((value) => value !== null) ?? source.items.length;
      let paired: SourceItem | null = null;
      for (let candidate = previous + 1; candidate < following; candidate++) {
        if (used.has(candidate)) continue;
        used.add(candidate);
        sourceIndex[idx] = candidate;
        paired = source.items[candidate] ?? null;
        break;
      }
      const prefix = ordered ? `${start + idx}. ` : `${source.marker} `;
      return serializeMergedItem(item, paired, prefix, source.indent || indent);
    })
    .join("\n");
}

function serializeMergedItem(item: JSONContent, source: SourceItem | null, prefix: string, indent: string): string {
  if (source === null) return serializeListItem(item, prefix, indent);
  const sourcePrefix = /^\s*(?:[-*+]|\d+\.)\s+/.exec(source.head)?.[0] ?? `${indent}${prefix}`;
  const lines: string[] = [];
  let listIndex = 0;
  (item.content ?? []).forEach((child, idx) => {
    if (idx === 0 && child.type === "paragraph") {
      const text = serializeInline(child.content);
      lines.push(text === source.headText ? source.head : `${sourcePrefix}${text}`);
    } else if (LIST_TYPES.has(child.type ?? "")) {
      const nested = source.children[listIndex] ?? null;
      listIndex += 1;
      lines.push(mergeList(child, nested, `${indent}  `));
    } else if (child.type === "paragraph") {
      lines.push(`${indent}  ${serializeInline(child.content)}`);
    } else {
      lines.push(serializeBlock(child, `${indent}  `));
    }
  });
  return lines.join("\n");
}
