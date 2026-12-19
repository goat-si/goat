import type { Root, RootContent } from "mdast";
import { unified, type Processor } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import { markdownWithCommonMarkCjkEmphasis } from "@goat2/shared/markdownCjkEmphasis";
import { markdownWithLeadingWhitespace } from "@goat2/shared/markdownLeadingWhitespace";
import { remarkKeepWindowsProsePaths } from "@goat2/shared/markdownWindowsPaths";
import { isWindowsAbsolutePath } from "@goat2/client/path";
import {
  absoluteFilePathMatches,
  inlineCodeFilePathCandidate,
  parseMarkdownFileLink,
} from "@goat2/client/markdown-links";
import { registerMemoryWarningEviction } from "./memoryWarningHooks";

const parser = unified().use(remarkParse).use(remarkGfm).use(remarkKeepWindowsProsePaths);
export type MarkdownNode = Root | RootContent;

const PARSE_CACHE_CAPACITY = 24;
const NORMALIZE_CACHE_CAPACITY = 24;
const STREAM_CACHE_CAPACITY = 24;
const EMPTY_FILE_HREFS: ReadonlySet<string> = new Set();

interface ParseCacheEntry {
  readonly markdown: string;
  readonly tree: Root;
}

interface NormalizeCacheEntry {
  readonly raw: string;
  readonly normalized: string;
}

const parseCache: ParseCacheEntry[] = [];
const normalizeCache: NormalizeCacheEntry[] = [];
let parseCallsForTesting = 0;
let parsedCharsForTesting = 0;

/**
 * Shared read-only AST cache across unchanged transform passes (adapted from T3 Code #49247).
 * Callers in this module and `parseMarkdownDocument` consumers never mutate the returned `Root`.
 */
function parse(markdown: string): Root {
  for (let i = parseCache.length - 1; i >= 0; i -= 1) {
    const entry = parseCache[i]!;
    if (entry.markdown === markdown) {
      if (i !== parseCache.length - 1) {
        parseCache.splice(i, 1);
        parseCache.push(entry);
      }
      return entry.tree;
    }
  }
  parseCallsForTesting += 1;
  parsedCharsForTesting += markdown.length;
  const tree = parser.parse(markdown);
  if (parseCache.length >= PARSE_CACHE_CAPACITY) {
    parseCache.shift();
  }
  parseCache.push({ markdown, tree });
  return tree;
}

export function getMarkdownParseStatsForTesting(): {
  readonly totalParseCalls: number;
  readonly totalParsedChars: number;
} {
  return {
    totalParseCalls: parseCallsForTesting,
    totalParsedChars: parsedCharsForTesting,
  };
}

export function resetMarkdownParseStatsForTesting(): void {
  parseCallsForTesting = 0;
  parsedCharsForTesting = 0;
}

export function clearMarkdownCaches(): void {
  parseCache.length = 0;
  normalizeCache.length = 0;
  streamRenderCache.length = 0;
  streamImageCache.length = 0;
}

registerMemoryWarningEviction(clearMarkdownCaches);

export function clearMarkdownCachesForTesting(): void {
  clearMarkdownCaches();
}

interface MarkdownEdit {
  readonly start: number;
  readonly end: number;
  readonly content: string;
}

/** remark-parse omits one initial BOM from its source offsets, so they index the text after it. */
export function splitLeadingBom(markdown: string): readonly [bom: string, source: string] {
  return markdown.startsWith("\uFEFF") ? ["\uFEFF", markdown.slice(1)] : ["", markdown];
}

function applyMarkdownEdits(markdown: string, edits: MarkdownEdit[]): string {
  if (edits.length === 0) return markdown;
  const [bom, source] = splitLeadingBom(markdown);
  const parts: string[] = [bom];
  let offset = 0;
  // AST traversal emits disjoint edits in source order.
  for (const edit of edits) {
    parts.push(source.slice(offset, edit.start), edit.content);
    offset = edit.end;
  }
  parts.push(source.slice(offset));
  return parts.join("");
}

function decodeCodePoint(codePoint: number, entity: string): string {
  if (!Number.isInteger(codePoint) || codePoint < 0 || codePoint > 0x10ffff) {
    return entity;
  }
  return String.fromCodePoint(codePoint);
}

export function decodeHtmlEntities(value: string): string {
  return value.replace(
    /&(?:#(\d+)|#x([0-9a-f]+)|amp|apos|gt|lt|nbsp|quot);/gi,
    (entity, decimal: string | undefined, hexadecimal: string | undefined) => {
      if (decimal) {
        return decodeCodePoint(Number.parseInt(decimal, 10), entity);
      }
      if (hexadecimal) {
        return decodeCodePoint(Number.parseInt(hexadecimal, 16), entity);
      }
      switch (entity.toLowerCase()) {
        case "&amp;":
          return "&";
        case "&apos;":
          return "'";
        case "&gt;":
          return ">";
        case "&lt;":
          return "<";
        case "&nbsp;":
          return "\u00a0";
        case "&quot;":
          return '"';
        default:
          return entity;
      }
    },
  );
}

const HTML_TAG = /<!--[\s\S]*?-->|<\/?[a-z](?:[^>"']|"[^"]*"|'[^']*')*>/gi;

function attribute(tag: string, name: string): string | null {
  const attributes = /([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/g;
  for (const match of tag.matchAll(attributes)) {
    if (match[1]?.toLowerCase() === name) {
      return decodeHtmlEntities(match[2] ?? match[3] ?? match[4] ?? "");
    }
  }
  return null;
}

function markdownDestination(url: string): string {
  return `<${url.replace(/&/g, "\\&").replace(/</g, "%3C").replace(/>/g, "%3E").replace(/\|/g, "%7C").replace(/\n/g, "")}>`;
}

const ANCHOR_TAG = /^<\/?a[\s/>]/i;

/** Replacements for the anchor tags still ahead, and how many emitted links are open. */
type AnchorState = { readonly pending: string[]; open: number };

// Code spans keep their text; an odd trailing backslash would escape the closing "]".
function escapeLinkLabel(text: string): string {
  return text
    .replace(/(`+)[\s\S]*?\1|\\*[[\]]/g, (match) =>
      match.startsWith("`") || match.length % 2 === 0
        ? match
        : `${match.slice(0, -1)}\\${match.slice(-1)}`,
    )
    .replace(/\\+$/, (slashes) => (slashes.length % 2 ? `${slashes}\\` : slashes));
}

// An unescaped "!" before the inserted "[" would turn the link into an image.
function bangBefore(text: string, index: number): boolean {
  if (text[index - 1] !== "!") return false;
  let backslashes = 0;
  while (text[index - 2 - backslashes] === "\\") backslashes += 1;
  return backslashes % 2 === 0;
}

/**
 * Pairs `<a>` tags in order. Only a closed anchor with an http(s) or mailto href becomes a
 * Markdown link; any other anchor keeps its text unlinked.
 */
function anchorMarkdown(tags: readonly string[]): AnchorState {
  const replacements = tags.map(() => "");
  const open: Array<{ index: number; href: string | undefined }> = [];
  tags.forEach((tag, index) => {
    if (tag[1] !== "/") {
      const href = attribute(tag, "href")?.trim();
      open.push({ index, href: href && /^(?:https?|mailto):/i.test(href) ? href : undefined });
      return;
    }
    const opening = open.pop();
    if (!opening?.href) return;
    replacements[opening.index] = "[";
    replacements[index] = `](${markdownDestination(opening.href)})`;
  });
  return { pending: replacements, open: 0 };
}

export function markdownHtmlTags(content: string): RegExpExecArray[] {
  // An HTML block such as <details> can also contain Markdown fences and code spans.
  const codeRanges: Array<{ start: number; end: number }> = [];
  const tags = [...content.matchAll(HTML_TAG)];
  let tagIndex = 0;
  const delimiters = [...content.matchAll(/`+|~{3,}/g)].filter((delimiter) => {
    while (tags[tagIndex] && tags[tagIndex]!.index + tags[tagIndex]![0].length <= delimiter.index)
      tagIndex += 1;
    const tag = tags[tagIndex];
    return !tag || delimiter.index < tag.index;
  });
  for (let index = 0; index < delimiters.length; index += 1) {
    const opening = delimiters[index]!;
    const lineStart = content.lastIndexOf("\n", opening.index - 1) + 1;
    const fenced =
      opening[0].length >= 3 && /^ {0,3}$/.test(content.slice(lineStart, opening.index));
    if (opening[0][0] === "~" && !fenced) continue;
    let closingIndex = -1;
    for (let candidate = index + 1; candidate < delimiters.length; candidate += 1) {
      const closing = delimiters[candidate]!;
      if (!fenced && closing[0] === opening[0]) {
        closingIndex = candidate;
        break;
      }
      if (!fenced || closing[0][0] !== opening[0][0] || closing[0].length < opening[0].length)
        continue;
      const start = content.lastIndexOf("\n", closing.index - 1) + 1;
      const nextLine = content.indexOf("\n", closing.index);
      const end = nextLine === -1 ? content.length : nextLine;
      if (
        /^ {0,3}$/.test(content.slice(start, closing.index)) &&
        /^\s*$/.test(content.slice(closing.index + closing[0].length, end))
      ) {
        closingIndex = candidate;
        break;
      }
    }
    if (closingIndex === -1) {
      if (!fenced) continue;
      // An unclosed fence runs to the end of the content, so no later opener matters.
      codeRanges.push({ start: opening.index, end: content.length });
      break;
    }
    const closing = delimiters[closingIndex]!;
    codeRanges.push({ start: opening.index, end: closing.index + closing[0].length });
    index = closingIndex;
  }
  return tags.filter(
    (tag) => !codeRanges.some((range) => tag.index >= range.start && tag.index < range.end),
  );
}

interface VideoTagState {
  open: number;
  emitted: boolean;
  label: string;
}

function lastPartChar(parts: readonly string[]): string {
  for (let i = parts.length - 1; i >= 0; i -= 1) {
    const part = parts[i];
    if (part && part.length > 0) return part.at(-1) ?? "";
  }
  return "";
}

function escapeTrailingUnescapedBang(parts: string[]): void {
  let partIndex = parts.length - 1;
  while (partIndex >= 0 && (parts[partIndex]?.length ?? 0) === 0) partIndex -= 1;
  if (partIndex < 0) return;
  const lastPart = parts[partIndex] ?? "";
  if (!lastPart.endsWith("!")) return;
  let backslashes = 0;
  let idx = partIndex;
  let charPos = lastPart.length - 2;
  while (idx >= 0) {
    const part = parts[idx] ?? "";
    while (charPos >= 0 && part[charPos] === "\\") {
      backslashes += 1;
      charPos -= 1;
    }
    if (charPos >= 0) break;
    idx -= 1;
    charPos = idx >= 0 ? (parts[idx]?.length ?? 0) - 1 : -1;
  }
  if (backslashes % 2 === 0) {
    parts[partIndex] = `${lastPart.slice(0, -1)}\\!`;
  }
}

/**
 * Called only for parsed HTML nodes, so Markdown code examples keep their literal tags.
 * `anchors` and `videos` are shared across sibling inline HTML nodes because each of those carries a single tag.
 */
export function markdownHtmlContent(
  content: string,
  options: {
    readonly anchors?: AnchorState;
    readonly videos?: VideoTagState;
    readonly inTableCell?: boolean;
  } = {},
): string {
  const tags = markdownHtmlTags(content);
  const anchors =
    options.anchors ??
    anchorMarkdown(tags.map((tag) => tag[0]).filter((tag) => ANCHOR_TAG.test(tag)));
  const videos: VideoTagState = options.videos ?? { open: 0, emitted: false, label: "" };
  const parts: string[] = [];
  let end = 0;
  for (const match of tags) {
    const text = content.slice(end, match.index);
    const segment = anchors.open > 0 ? escapeLinkLabel(text) : text;
    if (segment.length > 0) parts.push(segment);
    const replacement = htmlTagMarkdown(match[0], anchors, videos, options);
    if (replacement === "[") escapeTrailingUnescapedBang(parts);
    const emitted =
      anchors.open > 0 && /[\s[]/.test(lastPartChar(parts))
        ? replacement.replace(/^ /, "")
        : replacement;
    if (emitted.length > 0) parts.push(emitted);
    end = match.index + match[0].length;
  }
  const text = content.slice(end);
  parts.push(anchors.open > 0 ? escapeLinkLabel(text) : text);
  return parts.join("");
}

function htmlTagMarkdown(
  tag: string,
  anchors: AnchorState,
  videos: VideoTagState,
  options: { readonly inTableCell?: boolean },
): string {
  if (tag.startsWith("<!--")) return "";
  if (ANCHOR_TAG.test(tag)) {
    const replacement = anchors.pending.shift() ?? "";
    if (replacement === "[") anchors.open += 1;
    else if (replacement) anchors.open -= 1;
    return replacement;
  }
  if (/^<img\b/i.test(tag)) {
    const src = attribute(tag, "src");
    if (!src) return "";
    const alt = (attribute(tag, "alt") ?? "").replace(/[\\[\]&]/g, "\\$&");
    return `![${alt}](${markdownDestination(src)})`;
  }
  if (/^<video\b/i.test(tag)) {
    const selfClosing = /\/\s*>$/.test(tag);
    const label = (
      attribute(tag, "title") ??
      attribute(tag, "aria-label") ??
      attribute(tag, "alt") ??
      ""
    ).replace(/[\\[\]&]/g, "\\$&");
    const src = attribute(tag, "src");
    if (!selfClosing) {
      videos.open += 1;
      videos.emitted = Boolean(src);
      videos.label = label;
    }
    return src ? `![${label}](${markdownDestination(src)})` : "";
  }
  if (/^<\/video\s*>/i.test(tag)) {
    if (videos.open > 0) videos.open -= 1;
    if (videos.open === 0) {
      videos.emitted = false;
      videos.label = "";
    }
    return "";
  }
  if (/^<source\b/i.test(tag)) {
    if (videos.open <= 0 || videos.emitted) return "";
    const src = attribute(tag, "src");
    if (!src) return "";
    videos.emitted = true;
    return `![${videos.label}](${markdownDestination(src)})`;
  }
  // A line break would end the table row, so a cell keeps its content on one line.
  const cellBreak = " ";
  // A blank line inside an open link label would end the paragraph before its "]".
  const blockBreak = anchors.open > 0 ? " " : options.inTableCell ? cellBreak : "\n\n";
  if (/^<summary\b/i.test(tag)) return `${blockBreak}**`;
  if (/^<\/summary\s*>/i.test(tag)) return `**${blockBreak}`;
  if (/^<br\b/i.test(tag)) return options.inTableCell ? cellBreak : "  \n";
  if (/^<\/?(?:p|div|details)\b/i.test(tag)) return blockBreak;
  return "";
}

export function markdownWithHtml(markdown: string): string {
  if (!/<(?:!--|\/?[a-z])/i.test(markdown)) return markdown;
  const [, source] = splitLeadingBom(markdown);
  const edits: Array<{ start: number; end: number; content: string }> = [];
  const visit = (node: MarkdownNode, inTableCell: boolean, inLink: boolean) => {
    if (!("children" in node)) return;
    inTableCell ||= node.type === "tableCell";
    const children: readonly MarkdownNode[] = node.children;
    // Inline HTML arrives one tag per node, so anchors pair across phrasing siblings.
    const anchors =
      node.type === "root" || node.type === "blockquote" || node.type === "listItem"
        ? undefined
        : anchorMarkdown(
            children.flatMap((child) =>
              child.type === "html"
                ? markdownHtmlTags(child.value)
                    .map((tag) => tag[0])
                    .filter((tag) => ANCHOR_TAG.test(tag))
                : [],
            ),
          );
    const videos: VideoTagState | undefined =
      node.type === "root" || node.type === "blockquote" || node.type === "listItem"
        ? undefined
        : { open: 0, emitted: false, label: "" };
    for (const child of children) {
      const start = child.position?.start.offset;
      const end = child.position?.end.offset;
      const linkLabel = inLink || (anchors?.open ?? 0) > 0;
      if (child.type === "text") {
        if (linkLabel && start !== undefined && end !== undefined) {
          const content = escapeLinkLabel(source.slice(start, end));
          if (content !== source.slice(start, end)) edits.push({ start, end, content });
        }
        continue;
      }
      if (child.type !== "html") {
        visit(child, inTableCell, linkLabel);
        continue;
      }
      const content = markdownHtmlContent(child.value, { anchors, videos, inTableCell });
      if (start === undefined || end === undefined) continue;
      // Text before an outermost link is never edited, so this edit cannot overlap another.
      if (content.startsWith("[") && !linkLabel && bangBefore(source, start))
        edits.push({ start: start - 1, end: start, content: "\\!" });
      edits.push({ start, end, content });
    }
  };
  visit(parse(markdown), false, false);
  return applyMarkdownEdits(markdown, edits);
}

/** Reference definitions as authored, one line each, so a Windows destination keeps its backslashes. */
export function markdownReferenceDefinitions(markdown: string): string[] {
  if (!markdown.includes("]:")) return [];
  // Flattened as the renderer does it: a raw HTML block hides the definitions inside it.
  const flattened = markdownWithHtml(markdown);
  const [, source] = splitLeadingBom(flattened);
  const definitions: string[] = [];
  const visit = (node: MarkdownNode, quotes: number) => {
    if (node.type === "definition") {
      // A wrapped definition drops its indent and the enclosing quotes' markers, not a literal ">".
      const wrap = new RegExp(`(?:\\r\\n|\\r|\\n)(?:[ \\t]*>){0,${quotes}}[ \\t]*`, "g");
      definitions.push(
        source.slice(node.position?.start.offset, node.position?.end.offset).replace(wrap, " "),
      );
    }
    if (!("children" in node)) return;
    for (const child of node.children) visit(child, quotes + (node.type === "blockquote" ? 1 : 0));
  };
  visit(parse(flattened), 0);
  return definitions;
}

/**
 * A reply split into folds and cards renders each fragment as its own document, so each one
 * carries the reply's definitions. The first definition of a label wins, so the fragment's own
 * lead: the renderer then prefers them by its own label matching, with none reimplemented here.
 */
export function withReferenceDefinitions(
  fragment: string,
  replyDefinitions: ReadonlyArray<string>,
): string {
  if (replyDefinitions.length === 0 || !fragment.includes("[")) return fragment;
  const definitions = new Set([...markdownReferenceDefinitions(fragment), ...replyDefinitions]);
  return `${[...definitions].join("\n")}\n\n${fragment}`;
}

// Start only at the beginning of a backtick run to avoid retrying every suffix.
const INLINE_CODE_SPAN = /(?<!`)`+([^`\r\n]+)`+/g;

function isInlineCodeFileLink(code: string, fileLink: RegExp): boolean {
  return fileLink.test(code) || (/\s/.test(code) && inlineCodeFilePathCandidate(code) !== null);
}

export function markdownWithInlineFileLinks(markdown: string, fileLink: RegExp): string {
  return transformNativeMarkdown(markdown, fileLink, false);
}

function transformNativeMarkdown(
  markdown: string,
  fileLink: RegExp | undefined,
  tableBreaks: boolean,
): string {
  const breakTables = tableBreaks && mayHaveTableUnderText(markdown);
  let linkFiles = false;
  if (fileLink) {
    for (const [, code] of markdown.matchAll(INLINE_CODE_SPAN)) {
      if (isInlineCodeFileLink(code!.trim(), fileLink)) {
        linkFiles = true;
        break;
      }
    }
  }
  const linkProseFiles = fileLink !== undefined && absoluteFilePathMatches(markdown).length > 0;
  if (!linkFiles && !linkProseFiles && !breakTables) return markdown;
  const [, source] = splitLeadingBom(markdown);
  const edits: MarkdownEdit[] = [];
  const fileEdits: MarkdownEdit[] = [];
  let rewritesPipe = false;
  const visit = (node: MarkdownNode) => {
    if (linkFiles && node.type === "inlineCode") {
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      const escaped = node.value.replace(/[\\[\]&]/g, "\\$&");
      if (
        start !== undefined &&
        end !== undefined &&
        fileLink !== undefined &&
        isInlineCodeFileLink(node.value, fileLink) &&
        parseMarkdownFileLink(node.value) !== null &&
        !/[<>]/.test(node.value)
      ) {
        const edit = {
          start,
          end,
          content: `[${escaped}](<${escaped}>)`,
        };
        edits.push(edit);
        fileEdits.push(edit);
        if (node.value.includes("|")) rewritesPipe = true;
      }
    } else if (
      linkProseFiles &&
      node.type === "text" &&
      node.position?.start.offset !== undefined
    ) {
      const start = node.position.start.offset;
      const raw = source.slice(start, node.position.end.offset);
      for (const { index, path } of absoluteFilePathMatches(raw)) {
        // Source offsets stay valid for paths whose own text needs no Markdown decoding.
        if (raw !== node.value && /[\\&]/.test(path)) continue;
        const escaped = path.replace(/[\\[\]&]/g, "\\$&");
        const edit = {
          start: start + index,
          end: start + index + path.length,
          content: `[${escaped}](<${escaped}>)`,
        };
        edits.push(edit);
        fileEdits.push(edit);
      }
    } else if (node.type !== "link" && node.type !== "linkReference" && "children" in node)
      node.children.forEach((child, index) => {
        const previous = node.children[index - 1];
        const start = child.position?.start;
        if (
          breakTables &&
          child.type === "table" &&
          previous?.type === "paragraph" &&
          start?.offset !== undefined &&
          previous.position?.end.line === start.line - 1
        ) {
          let lineStart = start.offset;
          while (lineStart > 0 && !/[\r\n]/.test(source[lineStart - 1] ?? "")) lineStart -= 1;
          // Replace only the container prefix, leaving cell edits disjoint from the table break.
          const [, header = "", , ending = "\n", markers = ""] =
            /^([ \t>]*)([^\r\n]*)(\r\n|\r|\n)([ \t>]*)/.exec(source.slice(lineStart)) ?? [];
          edits.push({
            start: lineStart,
            end: lineStart + header.length,
            content: `${markers.trimEnd()}${ending}${markers}`,
          });
        }
        visit(child);
      });
  };
  visit(parse(markdown));
  // Rewritten pipes can change table structure, so preserve the original pass ordering.
  if (breakTables && rewritesPipe)
    return markdownWithTableBreaks(applyMarkdownEdits(markdown, fileEdits));
  return applyMarkdownEdits(markdown, edits);
}

// A delimiter row such as `|---|:--:|`, possibly inside a blockquote or list item.
function isTableDelimiterRow(line: string): boolean {
  if (!line.includes("-")) return false;
  const row = line.replace(/^[ \t>]+/, "").trim();
  return row
    .replace(/^\||\|$/g, "")
    .split("|")
    .every((cell) => /^:?-+:?$/.test(cell.trim()));
}

function mayHaveTableUnderText(markdown: string): boolean {
  if (!markdown.includes("|")) return false;
  const lines = markdown.split(/\r\n|\r|\n/);
  for (let index = 2; index < lines.length; index += 1) {
    if (isTableDelimiterRow(lines[index]!) && /[^\s>]/.test(lines[index - 2]!)) return true;
  }
  return false;
}

/** md4c starts tables only at paragraph starts; insert breaks to match GFM. */
export function markdownWithTableBreaks(markdown: string): string {
  return transformNativeMarkdown(markdown, undefined, true);
}

// `>` covers a destination continued on a blockquote line.
const WINDOWS_DESTINATION = /\](?:\(|:)[\s>]*<?(?:[A-Za-z]:[\\/]|\\\\)/;

interface DestinationToken {
  readonly start: { readonly offset: number };
  readonly end: { readonly offset: number };
}

// Markdown consumes Windows separators before punctuation; match shared remarkKeepWindowsPaths.
// Keep `\&` emitted by markdownWithHtml. This accepts authored Markdown only:
// already escaped output would be escaped twice.
function markdownWithWindowsPathDestinations(markdown: string): string {
  // Skips the extra parse for the common message that has no Windows destination.
  if (!WINDOWS_DESTINATION.test(markdown)) return markdown;
  const [, source] = splitLeadingBom(markdown);
  const edits: MarkdownEdit[] = [];
  function record(
    this: { resume(): string; sliceSerialize(token: DestinationToken): string },
    token: DestinationToken,
  ) {
    this.resume();
    const authored = this.sliceSerialize(token);
    if (!isWindowsAbsolutePath(authored) || !authored.includes("\\") || /[<>]/.test(authored))
      return;
    const start = token.start.offset;
    const end = token.end.offset;
    const escaped = authored.replace(/\\(?!&)/g, "\\\\");
    // A bare destination ends at an unescaped `)`, so wrap it to keep `\)` inside.
    const angled = source[start - 1] === "<";
    edits.push({ start, end, content: angled ? escaped : `<${escaped}>` });
  }
  unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(function (this: Processor) {
      (this.data().fromMarkdownExtensions ??= []).push({
        exit: { resourceDestinationString: record, definitionDestinationString: record },
      });
    })
    .parse(markdown);
  return applyMarkdownEdits(markdown, edits);
}

// Only a bare image paragraph gets a native image slot; a linked one would draw full width.
const isImage = (node: MarkdownNode) => node.type === "image" || node.type === "imageReference";
const isSpace = (node: MarkdownNode) =>
  node.type === "break" || (node.type === "text" && node.value.trim() === "");

/**
 * Native Markdown sizes an image as a block only when it starts its paragraph. These are the
 * images web puts on their own line: one alone on its source line, and the images that end a
 * paragraph after its text, like a screenshot after its caption. A row of those can't sit side
 * by side natively, so each gets its own paragraph.
 */
function markdownWithImageParagraphs(markdown: string): string {
  if (!markdown.includes("![")) return markdown;
  const [, source] = splitLeadingBom(markdown);
  const edits = new Map<number, MarkdownEdit>();
  const split = (start: number, gap: string) => {
    const ending = /\r\n?|\n/.exec(gap)?.[0] ?? "\n";
    edits.set(start, { start, end: start + gap.length, content: ending.repeat(2) });
  };
  for (const block of parse(markdown).children) {
    const blockStart = block.position?.start.offset;
    const blockEnd = block.position?.end.offset;
    if (block.type !== "paragraph" || blockStart === undefined || blockEnd === undefined) continue;
    let trailingStart: number | undefined;
    for (let index = block.children.length - 1; index >= 0; index--) {
      const child = block.children[index];
      if (!child) continue;
      if (isImage(child)) trailingStart = index;
      else if (!isSpace(child)) break;
    }
    block.children.forEach((child, index) => {
      const start = child.position?.start.offset;
      const end = child.position?.end.offset;
      if (!isImage(child) || start === undefined || end === undefined) return;
      const before = source.slice(blockStart, start);
      const after = source.slice(end, blockEnd);
      const ownsLine = /(?:^|\r|\n)[ \t]*$/.test(before) && /^[ \t]*\\?(?:\r\n?|\n|$)/.test(after);
      if (before.trim() && (ownsLine || (trailingStart !== undefined && index >= trailingStart))) {
        const gap = /[ \t]*(?:\\?(?:\r\n?|\n)[ \t]*)?$/.exec(before)?.[0];
        if (gap !== undefined) split(start - gap.length, gap);
      }
      if (ownsLine && after.trim()) {
        const gap = /^[ \t]*\\?(?:\r\n?|\n)[ \t]*/.exec(after)?.[0];
        if (gap !== undefined) split(end, gap);
      }
    });
  }
  return applyMarkdownEdits(
    markdown,
    [...edits.values()].sort((a, b) => a.start - b.start),
  );
}

// HTML wrappers can expose Markdown that wasn't in the first AST, so normalize them first.
export function normalizedMarkdown(markdown: string): string {
  for (let i = normalizeCache.length - 1; i >= 0; i -= 1) {
    const entry = normalizeCache[i]!;
    if (entry.raw === markdown) {
      if (i !== normalizeCache.length - 1) {
        normalizeCache.splice(i, 1);
        normalizeCache.push(entry);
      }
      return entry.normalized;
    }
  }
  const normalized = markdownWithCommonMarkCjkEmphasis(
    markdownWithWindowsPathDestinations(markdownWithHtml(markdown)),
  );
  if (normalizeCache.length >= NORMALIZE_CACHE_CAPACITY) {
    normalizeCache.shift();
  }
  normalizeCache.push({ raw: markdown, normalized });
  return normalized;
}

/**
 * Native MD4C parsers can drop empty GFM table cells written as adjacent pipes (`||`), shifting
 * subsequent columns or dropping embedded images in following cells. Insert a single space inside
 * empty table cells outside inline code spans while keeping code fences and prose untouched.
 */
function markdownWithNonEmptyTableCells(markdown: string): string {
  if (!markdown.includes("||")) return markdown;
  const [, source] = splitLeadingBom(markdown);
  const edits: MarkdownEdit[] = [];
  const visit = (node: MarkdownNode) => {
    if (node.type === "tableRow") {
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      if (start !== undefined && end !== undefined) {
        let codeTicks = 0;
        for (let i = start; i < end; i += 1) {
          const ch = source[i];
          if (ch === "`") {
            let run = 1;
            while (i + run < end && source[i + run] === "`") run += 1;
            if (codeTicks === 0) codeTicks = run;
            else if (codeTicks === run) codeTicks = 0;
            i += run - 1;
            continue;
          }
          if (codeTicks > 0) continue;
          if (ch === "\\") {
            i += 1;
            continue;
          }
          if (ch === "|" && i + 1 < end && source[i + 1] === "|") {
            edits.push({ start: i + 1, end: i + 1, content: " " });
          }
        }
      }
      return;
    }
    if ("children" in node) {
      for (const child of node.children) visit(child);
    }
  };
  visit(parse(markdown));
  return applyMarkdownEdits(markdown, edits);
}

export function markdownForNativeParsing(markdown: string): string {
  return markdownWithImageParagraphs(markdownWithNonEmptyTableCells(normalizedMarkdown(markdown)));
}

export function parseMarkdownDocument(markdown: string): Root {
  return parse(normalizedMarkdown(markdown));
}

// CommonMark Type 1-5 HTML blocks (and <details> folds) are the only HTML blocks that can
// continue across a blank line (`\n\n`).
const MULTILINE_HTML_BLOCK_HINT =
  /<!--|<\?|<![A-Z[]|<\/?(?:pre|script|style|textarea|details)\b/i;
const BLOCK_HTML_TAG_HINT = /<(?:!--|\?|![A-Z[]|\/?[a-z])/i;
const FENCE_MARKER_HINT = /`{3,}|~{3,}/;
const TOP_LEVEL_FENCE_OPEN = /^ {0,3}(`{3,}|~{3,})([^\n]*)$/;
// A line starting with whitespace, BOM, HTML tag (which markdownWithHtml may strip to expose
// leading spaces), or a list marker can continue an indented code block or loose list across
// a blank line, so never settle a split immediately before it.
const CONTINUATION_LINE_START = /^(?:[ \t]|\uFEFF|<|[-+*](?:[ \t]|$)|\d{1,9}[.)](?:[ \t]|$))/;

function requiresWholeDocumentTransform(markdown: string): boolean {
  return (
    markdown.includes("\r") ||
    markdown.includes("]:") ||
    (markdown.includes("]<") && markdown.includes(":"))
  );
}

function isClosingFence(trimmedLine: string, fenceChar: "`" | "~", minLength: number): boolean {
  let index = 0;
  while (index < trimmedLine.length && trimmedLine[index] === fenceChar) {
    index += 1;
  }
  if (index < minLength) return false;
  while (index < trimmedLine.length) {
    const ch = trimmedLine[index];
    if (ch !== " " && ch !== "\t") return false;
    index += 1;
  }
  return true;
}

/**
 * Validates that a tail slice after a cached `settledSource` cannot continue or alter the
 * preceding block (e.g. extra blank lines followed by an indented code/list line, list item,
 * or mid-document BOM).
 */
export function tailStartsWithSafeNonContinuation(markdown: string, offset: number): boolean {
  let cursor = offset;
  while (cursor < markdown.length && markdown[cursor] === "\n") {
    cursor += 1;
  }
  if (cursor >= markdown.length) return false;
  const nl = markdown.indexOf("\n", cursor);
  const firstLine = nl === -1 ? markdown.slice(cursor) : markdown.slice(cursor, nl);
  return !CONTINUATION_LINE_START.test(firstLine);
}

/**
 * Finds the furthest offset in `markdown` (starting from a previously settled `startOffset`)
 * where all preceding top-level blocks are permanently closed by a strictly empty blank line
 * followed by a complete non-continuation line. Returns `0` if whole-document parsing is
 * required (e.g. CR/CRLF line endings or reference definitions `]:`).
 */
export function findSafeSettledPrefixEnd(markdown: string, startOffset: number): number {
  if (requiresWholeDocumentTransform(markdown)) return 0;
  let safeEnd = startOffset;
  let cursor = startOffset;
  let openFenceChar: "`" | "~" | null = null;
  let openFenceLen = 0;
  let sawNonBlankSinceSplit = false;
  let sawBlankAfterBlock = false;
  let inListOrIndentedBlock = false;
  let blockHasHtmlTag = false;
  let blockHasFenceHint = false;

  while (cursor < markdown.length) {
    const nl = markdown.indexOf("\n", cursor);
    // An unterminated trailing line may still gain list markers on the next streamed chunk.
    if (nl === -1) break;
    const lineStart = cursor;
    const line = markdown.slice(lineStart, nl);
    cursor = nl + 1;

    if (openFenceChar !== null) {
      const trimmed = line.replace(/^ {0,3}/, "");
      if (isClosingFence(trimmed, openFenceChar, openFenceLen)) {
        openFenceChar = null;
        openFenceLen = 0;
      }
      continue;
    }

    if (line.length === 0) {
      if (sawNonBlankSinceSplit) {
        sawBlankAfterBlock = true;
      }
      continue;
    }

    const isContinuationLine = CONTINUATION_LINE_START.test(line);
    if (sawBlankAfterBlock) {
      if (!isContinuationLine) {
        safeEnd = lineStart;
        sawNonBlankSinceSplit = false;
        inListOrIndentedBlock = false;
        blockHasHtmlTag = false;
        blockHasFenceHint = false;
      } else {
        // Blank line followed by a continuation line stays inside the current list/indented block.
        inListOrIndentedBlock = true;
      }
      sawBlankAfterBlock = false;
    }

    sawNonBlankSinceSplit = true;
    if (isContinuationLine) {
      inListOrIndentedBlock = true;
    }

    // Only open a clean top-level code fence when not inside a list/indented or HTML block.
    if (!inListOrIndentedBlock && !blockHasHtmlTag) {
      const fenceMatch = TOP_LEVEL_FENCE_OPEN.exec(line);
      if (fenceMatch) {
        const marker = fenceMatch[1];
        const info = fenceMatch[2] ?? "";
        if (marker !== undefined && (marker[0] !== "`" || !info.includes("`"))) {
          openFenceChar = marker[0] as "`" | "~";
          openFenceLen = marker.length;
          continue;
        }
      }
    }

    if (MULTILINE_HTML_BLOCK_HINT.test(line)) {
      // Type 1-5 HTML blocks and <details> can span blank lines; stop advancing safeEnd.
      break;
    }

    const lineHasHtmlTag = BLOCK_HTML_TAG_HINT.test(line);
    const lineHasFenceHint = FENCE_MARKER_HINT.test(line);
    if (lineHasHtmlTag) blockHasHtmlTag = true;
    if (lineHasFenceHint) blockHasFenceHint = true;

    // Bail out of further settling when a block mixes lists or HTML with fence markers
    // (prevents fence parity desync or HTML-stripped tags exposing a column-0 fence).
    if ((inListOrIndentedBlock && lineHasFenceHint) || (blockHasHtmlTag && blockHasFenceHint)) {
      break;
    }
  }

  return safeEnd;
}

type FileEmbedLabeler = (href: string, standalone: boolean) => string | null;

interface StreamRenderCacheEntry {
  readonly fileLinkSource: string;
  readonly fileLinkFlags: string;
  readonly preserveLeadingWhitespace: boolean;
  readonly hasFileEmbedLabel: boolean;
  settledFileEmbedLabel: FileEmbedLabeler | undefined;
  lastFileEmbedLabel: FileEmbedLabeler | undefined;
  settledSource: string;
  settledOutput: string;
  settledFileHrefs: ReadonlySet<string>;
  lastInput: string;
  lastOutput: string;
  lastFileHrefs: ReadonlySet<string>;
}

const streamRenderCache: StreamRenderCacheEntry[] = [];

function renderNativeMarkdownSegment(
  markdown: string,
  fileLink: RegExp,
  fileEmbedLabel: FileEmbedLabeler | undefined,
  preserveLeadingWhitespace: boolean,
): {
  readonly markdown: string;
  readonly fileHrefs: ReadonlySet<string>;
  readonly usedFileEmbedLabel: boolean;
} {
  const parsed = markdownForNativeParsing(markdown);
  if (fileEmbedLabel === undefined) {
    const content = transformNativeMarkdown(parsed, fileLink, true);
    if (!preserveLeadingWhitespace) {
      return { markdown: content, fileHrefs: EMPTY_FILE_HREFS, usedFileEmbedLabel: false };
    }
    // markdownWithLeadingWhitespace mutates the AST in place; pass a fresh uncached parse.
    return {
      markdown: markdownWithLeadingWhitespace(content, (text) => parser.parse(text)),
      fileHrefs: EMPTY_FILE_HREFS,
      usedFileEmbedLabel: false,
    };
  }
  if (!parsed.includes("![")) {
    const combined = transformNativeMarkdown(parsed, fileLink, true);
    if (!combined.includes("![")) {
      return { markdown: combined, fileHrefs: EMPTY_FILE_HREFS, usedFileEmbedLabel: false };
    }
  }
  const content = markdownWithInlineFileLinks(parsed, fileLink);
  const files = markdownWithFileEmbeds(content, fileEmbedLabel);
  return {
    markdown: markdownWithTableBreaks(files.markdown),
    fileHrefs: files.fileHrefs,
    usedFileEmbedLabel: true,
  };
}

export function renderNativeMarkdownUnsplitForTesting(
  markdown: string,
  fileLink: RegExp,
  preserveLeadingWhitespace = false,
): string {
  return renderNativeMarkdownSegment(markdown, fileLink, undefined, preserveLeadingWhitespace)
    .markdown;
}

function unionFileHrefs(
  a: ReadonlySet<string>,
  b: ReadonlySet<string>,
): ReadonlySet<string> {
  if (a.size === 0) return b;
  if (b.size === 0) return a;
  const merged = new Set<string>(a);
  for (const href of b) merged.add(href);
  return merged;
}

function renderNativeMarkdownCached(
  markdown: string,
  fileLink: RegExp,
  fileEmbedLabel: FileEmbedLabeler | undefined,
  preserveLeadingWhitespace: boolean,
): { readonly markdown: string; readonly fileHrefs: ReadonlySet<string> } {
  const fileLinkSource = fileLink.source;
  const fileLinkFlags = fileLink.flags;
  const hasFileEmbedLabel = fileEmbedLabel !== undefined;

  // 1. Exact repeat hit on any cached entry.
  for (let i = streamRenderCache.length - 1; i >= 0; i -= 1) {
    const entry = streamRenderCache[i];
    if (
      entry !== undefined &&
      entry.lastInput === markdown &&
      entry.fileLinkSource === fileLinkSource &&
      entry.fileLinkFlags === fileLinkFlags &&
      entry.preserveLeadingWhitespace === preserveLeadingWhitespace &&
      entry.hasFileEmbedLabel === hasFileEmbedLabel &&
      (!hasFileEmbedLabel || entry.lastFileEmbedLabel === fileEmbedLabel)
    ) {
      if (i !== streamRenderCache.length - 1) {
        streamRenderCache.splice(i, 1);
        streamRenderCache.push(entry);
      }
      return { markdown: entry.lastOutput, fileHrefs: entry.lastFileHrefs };
    }
  }

  // 2. Append-only streaming continuation hit (reuse already-transformed settled prefix).
  let matchedEntry: StreamRenderCacheEntry | undefined;
  let matchedIndex = -1;
  if (!requiresWholeDocumentTransform(markdown)) {
    for (let i = streamRenderCache.length - 1; i >= 0; i -= 1) {
      const entry = streamRenderCache[i];
      if (
        entry !== undefined &&
        entry.fileLinkSource === fileLinkSource &&
        entry.fileLinkFlags === fileLinkFlags &&
        entry.preserveLeadingWhitespace === preserveLeadingWhitespace &&
        entry.hasFileEmbedLabel === hasFileEmbedLabel &&
        (!hasFileEmbedLabel ||
          entry.settledFileEmbedLabel === undefined ||
          entry.settledFileEmbedLabel === fileEmbedLabel) &&
        entry.settledSource.length > 0 &&
        markdown.length >= entry.settledSource.length &&
        markdown.startsWith(entry.settledSource) &&
        tailStartsWithSafeNonContinuation(markdown, entry.settledSource.length)
      ) {
        matchedEntry = entry;
        matchedIndex = i;
        break;
      }
    }
  }

  if (matchedEntry !== undefined) {
    if (matchedIndex !== streamRenderCache.length - 1) {
      streamRenderCache.splice(matchedIndex, 1);
      streamRenderCache.push(matchedEntry);
    }
    const prevSettledLen = matchedEntry.settledSource.length;
    const nextSettledLen = findSafeSettledPrefixEnd(markdown, prevSettledLen);
    if (nextSettledLen > prevSettledLen) {
      const deltaSource = markdown.slice(prevSettledLen, nextSettledLen);
      const deltaResult = renderNativeMarkdownSegment(
        deltaSource,
        fileLink,
        fileEmbedLabel,
        preserveLeadingWhitespace,
      );
      matchedEntry.settledSource = markdown.slice(0, nextSettledLen);
      matchedEntry.settledOutput += deltaResult.markdown;
      matchedEntry.settledFileHrefs = unionFileHrefs(
        matchedEntry.settledFileHrefs,
        deltaResult.fileHrefs,
      );
      if (deltaResult.usedFileEmbedLabel) {
        matchedEntry.settledFileEmbedLabel = fileEmbedLabel;
      }
    }
    const tailSource = markdown.slice(matchedEntry.settledSource.length);
    const tailResult =
      tailSource.length === 0
        ? { markdown: "", fileHrefs: EMPTY_FILE_HREFS, usedFileEmbedLabel: false }
        : renderNativeMarkdownSegment(
            tailSource,
            fileLink,
            fileEmbedLabel,
            preserveLeadingWhitespace,
          );
    const output = matchedEntry.settledOutput + tailResult.markdown;
    const fileHrefs = unionFileHrefs(matchedEntry.settledFileHrefs, tailResult.fileHrefs);
    matchedEntry.lastInput = markdown;
    matchedEntry.lastOutput = output;
    matchedEntry.lastFileHrefs = fileHrefs;
    matchedEntry.lastFileEmbedLabel = fileEmbedLabel;
    return { markdown: output, fileHrefs };
  }

  // 3. Cold transform (seed settled prefix if safe boundaries already exist).
  const initialSettledLen = findSafeSettledPrefixEnd(markdown, 0);
  if (initialSettledLen > 0) {
    const settledSource = markdown.slice(0, initialSettledLen);
    const settledResult = renderNativeMarkdownSegment(
      settledSource,
      fileLink,
      fileEmbedLabel,
      preserveLeadingWhitespace,
    );
    const tailSource = markdown.slice(initialSettledLen);
    const tailResult =
      tailSource.length === 0
        ? { markdown: "", fileHrefs: EMPTY_FILE_HREFS, usedFileEmbedLabel: false }
        : renderNativeMarkdownSegment(
            tailSource,
            fileLink,
            fileEmbedLabel,
            preserveLeadingWhitespace,
          );
    const output = settledResult.markdown + tailResult.markdown;
    const fileHrefs = unionFileHrefs(settledResult.fileHrefs, tailResult.fileHrefs);
    if (streamRenderCache.length >= STREAM_CACHE_CAPACITY) {
      streamRenderCache.shift();
    }
    streamRenderCache.push({
      fileLinkSource,
      fileLinkFlags,
      preserveLeadingWhitespace,
      hasFileEmbedLabel,
      settledFileEmbedLabel: settledResult.usedFileEmbedLabel ? fileEmbedLabel : undefined,
      lastFileEmbedLabel: fileEmbedLabel,
      settledSource,
      settledOutput: settledResult.markdown,
      settledFileHrefs: settledResult.fileHrefs,
      lastInput: markdown,
      lastOutput: output,
      lastFileHrefs: fileHrefs,
    });
    return { markdown: output, fileHrefs };
  }

  const fullResult = renderNativeMarkdownSegment(
    markdown,
    fileLink,
    fileEmbedLabel,
    preserveLeadingWhitespace,
  );
  if (streamRenderCache.length >= STREAM_CACHE_CAPACITY) {
    streamRenderCache.shift();
  }
  streamRenderCache.push({
    fileLinkSource,
    fileLinkFlags,
    preserveLeadingWhitespace,
    hasFileEmbedLabel,
    settledFileEmbedLabel: undefined,
    lastFileEmbedLabel: fileEmbedLabel,
    settledSource: "",
    settledOutput: "",
    settledFileHrefs: EMPTY_FILE_HREFS,
    lastInput: markdown,
    lastOutput: fullResult.markdown,
    lastFileHrefs: fullResult.fileHrefs,
  });
  return fullResult;
}

export function markdownForNativeRendering(
  markdown: string,
  fileLink: RegExp,
  preserveLeadingWhitespace = false,
): string {
  return renderNativeMarkdownCached(markdown, fileLink, undefined, preserveLeadingWhitespace)
    .markdown;
}

export function markdownForNativeRenderingWithFileEmbeds(
  markdown: string,
  fileLink: RegExp,
  fileEmbedLabel: FileEmbedLabeler,
): { readonly markdown: string; readonly fileHrefs: ReadonlySet<string> } {
  return renderNativeMarkdownCached(markdown, fileLink, fileEmbedLabel, false);
}

interface StreamImageCacheEntry {
  settledSource: string;
  settledSources: readonly string[];
  lastInput: string;
  lastSources: readonly string[];
}

const streamImageCache: StreamImageCacheEntry[] = [];

function extractImageSourcesFromRoot(root: Root): string[] {
  const definitions = new Map<string, string>();
  const collect = (node: MarkdownNode) => {
    if (node.type === "definition") {
      const identifier = node.identifier.toUpperCase();
      if (!definitions.has(identifier)) definitions.set(identifier, node.url);
    }
    if ("children" in node) node.children.forEach(collect);
  };
  collect(root);
  const sources = new Set<string>();
  const visit = (node: MarkdownNode) => {
    if (node.type === "image") sources.add(node.url);
    if (node.type === "imageReference") {
      const url = definitions.get(node.identifier.toUpperCase());
      if (url !== undefined) sources.add(url);
    }
    if ("children" in node) node.children.forEach(visit);
  };
  visit(root);
  return [...sources];
}

function extractImageSourcesFromSegment(segment: string): string[] {
  if (!segment.includes("![") && !/<(?:img|video)\b/i.test(segment)) return [];
  return extractImageSourcesFromRoot(parseMarkdownDocument(segment));
}

function mergeUniqueStrings(
  first: readonly string[],
  second: readonly string[],
): string[] {
  if (first.length === 0) return [...second];
  if (second.length === 0) return [...first];
  const merged = new Set<string>(first);
  for (const item of second) merged.add(item);
  return [...merged];
}

/**
 * Incremental streaming-friendly counterpart to `markdownImageSources` using settled-prefix
 * caching when no CR/CRLF or reference definitions are present.
 */
export function markdownDocumentImageSources(markdown: string): string[] {
  if (!markdown.includes("![") && !/<(?:img|video)\b/i.test(markdown)) return [];

  for (let i = streamImageCache.length - 1; i >= 0; i -= 1) {
    const entry = streamImageCache[i];
    if (entry !== undefined && entry.lastInput === markdown) {
      if (i !== streamImageCache.length - 1) {
        streamImageCache.splice(i, 1);
        streamImageCache.push(entry);
      }
      return [...entry.lastSources];
    }
  }

  if (!requiresWholeDocumentTransform(markdown)) {
    for (let i = streamImageCache.length - 1; i >= 0; i -= 1) {
      const entry = streamImageCache[i];
      if (
        entry !== undefined &&
        entry.settledSource.length > 0 &&
        markdown.length >= entry.settledSource.length &&
        markdown.startsWith(entry.settledSource) &&
        tailStartsWithSafeNonContinuation(markdown, entry.settledSource.length)
      ) {
        if (i !== streamImageCache.length - 1) {
          streamImageCache.splice(i, 1);
          streamImageCache.push(entry);
        }
        const prevLen = entry.settledSource.length;
        const nextLen = findSafeSettledPrefixEnd(markdown, prevLen);
        if (nextLen > prevLen) {
          const delta = extractImageSourcesFromSegment(markdown.slice(prevLen, nextLen));
          entry.settledSource = markdown.slice(0, nextLen);
          entry.settledSources = mergeUniqueStrings(entry.settledSources, delta);
        }
        const tail = extractImageSourcesFromSegment(markdown.slice(entry.settledSource.length));
        const combined = mergeUniqueStrings(entry.settledSources, tail);
        entry.lastInput = markdown;
        entry.lastSources = combined;
        return [...combined];
      }
    }

    const initialSettledLen = findSafeSettledPrefixEnd(markdown, 0);
    if (initialSettledLen > 0) {
      const settledSource = markdown.slice(0, initialSettledLen);
      const settledSources = extractImageSourcesFromSegment(settledSource);
      const tailSources = extractImageSourcesFromSegment(markdown.slice(initialSettledLen));
      const combined = mergeUniqueStrings(settledSources, tailSources);
      if (streamImageCache.length >= STREAM_CACHE_CAPACITY) {
        streamImageCache.shift();
      }
      streamImageCache.push({
        settledSource,
        settledSources,
        lastInput: markdown,
        lastSources: combined,
      });
      return [...combined];
    }
  }

  const fullSources = extractImageSourcesFromRoot(parseMarkdownDocument(markdown));
  if (streamImageCache.length >= STREAM_CACHE_CAPACITY) {
    streamImageCache.shift();
  }
  streamImageCache.push({
    settledSource: "",
    settledSources: [],
    lastInput: markdown,
    lastSources: fullSources,
  });
  return [...fullSources];
}

/** Native media slots only cover standalone images; nested file embeds must become links. */
export function markdownWithFileEmbeds(
  markdown: string,
  label: (href: string, standalone: boolean) => string | null,
): { markdown: string; fileHrefs: ReadonlySet<string> } {
  const fileHrefs = new Set<string>();
  if (!markdown.includes("![")) return { markdown, fileHrefs };
  const root = parse(markdown);
  const topLevelBlocks = new Set<MarkdownNode>(root.children);
  const definitions = new Map<string, string>();
  const collect = (node: MarkdownNode) => {
    if (node.type === "definition") {
      const identifier = node.identifier.toUpperCase();
      if (!definitions.has(identifier)) definitions.set(identifier, node.url);
    }
    if ("children" in node) node.children.forEach(collect);
  };
  collect(root);
  const edits: Array<{ start: number; end: number; content: string }> = [];
  const visit = (node: MarkdownNode, standalone = false, insideLink = false) => {
    if (node.type === "image" || node.type === "imageReference") {
      const href =
        node.type === "image" ? node.url : definitions.get(node.identifier.toUpperCase());
      const name = href === undefined ? null : label(href, standalone);
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      if (href !== undefined && name !== null && start !== undefined && end !== undefined) {
        const text = name.replace(/[\\[\]`*_~|&<>]/g, "\\$&");
        const url = href.replace(/[\\&]/g, "\\$&").replace(/</g, "%3C").replace(/>/g, "%3E");
        edits.push({ start, end, content: insideLink ? text : `[${text}](<${url}>)` });
        fileHrefs.add(href);
      }
    }
    if ("children" in node)
      node.children.forEach((child) =>
        visit(
          child,
          node.type === "paragraph" && node.children.length === 1 && topLevelBlocks.has(node),
          insideLink || node.type === "link" || node.type === "linkReference",
        ),
      );
  };
  visit(root);
  return { markdown: applyMarkdownEdits(markdown, edits), fileHrefs };
}
