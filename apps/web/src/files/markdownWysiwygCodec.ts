// Lossless Markdown <-> TipTap 3 JSON/HTML codec for the Right Panel Files Live WYSIWYG editor.
// Preserves YAML frontmatter, GFM tables, Mermaid diagrams, GitHub Alerts, block math, raw HTML,
// reference definitions, inline images, and original line endings byte-for-byte verbatim while
// letting headings, prose, formatting, links, lists, task checklists, quotes, and code blocks edit live.
import type { JSONContent } from "@tiptap/core";
import { parseFenceOpenerLine } from "@goat2/client/fence-opener";

export type RawMarkdownBlockKind = "table" | "mermaid" | "html" | "math" | "callout" | "raw";

export interface MarkdownEnvelope {
  readonly frontmatter: string;
  readonly body: string;
  readonly eol: "\n" | "\r\n";
  readonly hasTrailingNewline: boolean;
}

const FRONTMATTER_RE = /^---\r?\n[\s\S]*?\r?\n---(?:\r?\n(?:[ \t]*\r?\n)*|$)/;
const TABLE_SEPARATOR_RE = /^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|?\s*$/;
const HTML_BLOCK_START_RE = /^\s*<(?:!--|!DOCTYPE|[a-zA-Z][\w-]*(?:\s|>|\/|$))/;
const REF_DEF_RE = /^\s*\[(?:\^)?[^\]]+\]:\s+/;
const ALERT_START_RE = /^\s*>\s*\[!(?:NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*$/i;
const TASK_ITEM_RE = /^(\s*)[-*+]\s+\[([ xX])\]\s+(.*)$/;
const LIST_ITEM_RE = /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/;

export function splitMarkdownFrontmatter(markdown: string): MarkdownEnvelope {
  const eol: "\n" | "\r\n" = markdown.includes("\r\n") ? "\r\n" : "\n";
  const hasTrailingNewline = markdown.endsWith("\n");
  const normalized = markdown.replace(/\r\n?/g, "\n");
  const fmMatch = FRONTMATTER_RE.exec(normalized);
  if (fmMatch) {
    const frontmatter = fmMatch[0];
    const body = normalized.slice(frontmatter.length);
    return { frontmatter, body, eol, hasTrailingNewline };
  }
  return { frontmatter: "", body: normalized, eol, hasTrailingNewline };
}

function escapeHtml(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function encodeRawAttr(raw: string): string {
  return escapeHtml(encodeURIComponent(raw));
}

export function decodeRawAttr(encoded: string): string {
  try {
    return decodeURIComponent(encoded);
  } catch {
    return encoded;
  }
}

function isSafeLinkHref(href: string): boolean {
  const trimmed = href.trim();
  if (!trimmed) return false;
  if (trimmed.startsWith("#") || trimmed.startsWith("/") || trimmed.startsWith("./") || trimmed.startsWith("../")) {
    return true;
  }
  if (/^(?:https?:|mailto:)/i.test(trimmed)) return true;
  return !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(trimmed);
}

function renderRawInlineSpan(raw: string): string {
  return `<span data-raw-inline-markdown="" data-raw-content="${encodeRawAttr(raw)}"></span>`;
}

function renderInlineMarkdownToHtml(raw: string): string {
  const tokens: Array<{ readonly html: string; readonly raw: string }> = [];
  const stash = (html: string, originalRaw: string): string => {
    const idx = tokens.length;
    tokens.push({ html, raw: originalRaw });
    return `\u0000TOK${idx}\u0000`;
  };
  const expandTokens = (input: string, field: "html" | "raw" = "html"): string => {
    let cur = input;
    for (let pass = 0; pass < 8; pass += 1) {
      const next = cur.replace(/\u0000TOK(\d+)\u0000/g, (_m, idxStr: string) => tokens[Number(idxStr)]?.[field] ?? "");
      if (next === cur) break;
      cur = next;
    }
    return cur;
  };

  // 1. Preserve linked images/badges ([![alt](img)](href)) verbatim before standalone images or links.
  let text = raw.replace(/\[!\[[^\]]*\]\([^)\n]+\)\]\([^)\s\n]+\)/g, (match) =>
    stash(renderRawInlineSpan(match), match),
  );

  // 2. Preserve inline code spans so inner syntax stays literal.
  text = text.replace(/`([^`\n]+)`/g, (match, code: string) =>
    stash(`<code>${escapeHtml(code)}</code>`, match),
  );

  // 3. Preserve inline markdown images verbatim as lossless inline atoms.
  text = text.replace(/!\[[^\]]*\]\([^)\n]+\)/g, (match) =>
    stash(renderRawInlineSpan(match), match),
  );

  // 4. Preserve inline footnotes [^id] and inline math $...$ verbatim.
  text = text.replace(/\[\^[^\]\s]+\]/g, (match) => stash(renderRawInlineSpan(match), match));
  text = text.replace(/(^|[^\\$])\$([^$\n]+?)\$/g, (_m, prefix: string, expr: string) => {
    const mathRaw = `$${expr}$`;
    return `${prefix}${stash(renderRawInlineSpan(mathRaw), mathRaw)}`;
  });

  // 5. Preserve raw inline HTML tags (e.g. <kbd>⌘K</kbd>, <sup>1</sup>, <br/>) verbatim.
  text = text.replace(/<[a-zA-Z][\w-]*(?:\s[^>\n]*)?>[^<\n]*<\/[a-zA-Z][\w-]*>|<[a-zA-Z][\w-]*(?:\s[^>\n]*)?\s*\/>/g, (match) => {
    return stash(renderRawInlineSpan(match), match);
  });

  // 6. Markdown links [label](href) -> TipTap Link mark (or lossless raw inline if unsafe or wrapping code/atoms).
  text = text.replace(/\[([^\]\n]+)\]\(([^)\s\n]+)\)/g, (full, label: string, href: string) => {
    const rawLink = expandTokens(full, "raw");
    const renderedLabel = expandTokens(formatInlineMarks(escapeHtml(label)), "html");
    if (!isSafeLinkHref(href) || /<(?:code|span\s+data-raw-inline-markdown)/.test(renderedLabel)) {
      return stash(renderRawInlineSpan(rawLink), rawLink);
    }
    return stash(`<a href="${escapeHtml(href)}">${renderedLabel}</a>`, rawLink);
  });

  text = formatInlineMarks(escapeHtml(text));

  return expandTokens(text, "html");
}

function formatInlineMarks(escaped: string): string {
  let out = escaped;
  out = out.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
  out = out.replace(/~~([^~\n]+)~~/g, "<s>$1</s>");
  out = out.replace(/(^|[^\w*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");
  // In prose a CJK neighbour can flank punctuation, never an identifier.
  out = out.replace(/(^|[\s([{"']|[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}](?=_[\p{P}\p{S}]))_([^_\n]+)_(?=$|[\s.,;:!?)\]}"']|(?<=[\p{P}\p{S}]_)[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}])/gu, "$1<em>$2</em>");
  return out;
}

function renderRawBlockHtml(kind: RawMarkdownBlockKind, raw: string): string {
  return `<div data-raw-markdown-block="" data-raw-kind="${kind}" data-raw-content="${encodeRawAttr(raw)}"></div>`;
}

function isTableStart(lines: readonly string[], index: number): boolean {
  const header = lines[index] ?? "";
  const separator = lines[index + 1] ?? "";
  if (!header.includes("|") || !separator.includes("-")) return false;
  if (!separator.includes("|")) return false;
  return TABLE_SEPARATOR_RE.test(separator);
}

interface ListFrame {
  readonly kind: "ul" | "ol";
  readonly indent: number;
}

/** Convert Markdown body (without frontmatter) into clean semantic HTML for TipTap WYSIWYG. */
export function markdownBodyToWysiwygHtml(body: string): string {
  const normalized = body.replace(/\r\n?/g, "\n");
  if (normalized.trim().length === 0) return "<p></p>";

  const lines = normalized.split("\n");
  const html: string[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";

    if (line.trim().length === 0) {
      i += 1;
      continue;
    }

    // Fenced code block (``` or ~~~), including info strings with metadata (e.g. ```ts title="app.ts").
    const fenceMatch = parseFenceOpenerLine(line.trimStart(), { indent: "none", forbiddenInInfo: "\n" });
    if (fenceMatch && !(fenceMatch.marker === "`" && fenceMatch.info.includes("`"))) {
      const fence = fenceMatch.fence;
      const fenceChar = fence[0] ?? "`";
      const fenceLen = fence.length;
      const infoString = fenceMatch.info.trim();
      const lang = infoString.split(/\s+/)[0] ?? "";
      const hasMetadata = infoString.length > lang.length;
      const rawLines = [line];
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length) {
        const cur = lines[i] ?? "";
        const closeRe = new RegExp(`^${fenceChar}{${fenceLen},}\\s*$`);
        if (closeRe.test(cur.trimStart())) {
          rawLines.push(cur);
          i += 1;
          break;
        }
        rawLines.push(cur);
        codeLines.push(cur);
        i += 1;
      }
      if (lang.toLowerCase() === "mermaid") {
        html.push(renderRawBlockHtml("mermaid", rawLines.join("\n")));
      } else if (hasMetadata) {
        html.push(renderRawBlockHtml("raw", rawLines.join("\n")));
      } else {
        const classAttr = lang ? ` class="language-${escapeHtml(lang)}"` : "";
        html.push(`<pre><code${classAttr}>${escapeHtml(codeLines.join("\n"))}</code></pre>`);
      }
      continue;
    }

    // Display math block (single-line $$...$$ or multi-line $$ ... $$)
    const trimmedLine = line.trim();
    if (trimmedLine.startsWith("$$") && trimmedLine.endsWith("$$") && trimmedLine.length > 4) {
      html.push(renderRawBlockHtml("math", line));
      i += 1;
      continue;
    }
    if (trimmedLine === "$$" || (trimmedLine.startsWith("$$") && !trimmedLine.slice(2).includes("$$"))) {
      const mathLines = [line];
      i += 1;
      while (i < lines.length) {
        const cur = lines[i] ?? "";
        mathLines.push(cur);
        i += 1;
        if (cur.trim().endsWith("$$")) break;
      }
      html.push(renderRawBlockHtml("math", mathLines.join("\n")));
      continue;
    }

    // GFM table block (header + delimiter + rows) -> lossless visual atom block
    if (isTableStart(lines, i)) {
      const tableLines = [lines[i] ?? "", lines[i + 1] ?? ""];
      i += 2;
      while (i < lines.length) {
        const cur = lines[i] ?? "";
        if (cur.trim().length === 0 || !cur.includes("|")) break;
        tableLines.push(cur);
        i += 1;
      }
      html.push(renderRawBlockHtml("table", tableLines.join("\n")));
      continue;
    }

    // Raw HTML block -> lossless atom block
    if (HTML_BLOCK_START_RE.test(line)) {
      const htmlLines = [line];
      i += 1;
      while (i < lines.length && (lines[i] ?? "").trim().length > 0) {
        htmlLines.push(lines[i] ?? "");
        i += 1;
      }
      html.push(renderRawBlockHtml("html", htmlLines.join("\n")));
      continue;
    }

    // Reference link definition or footnote definition -> lossless raw block
    if (REF_DEF_RE.test(line)) {
      const refLines = [line];
      i += 1;
      while (i < lines.length && (REF_DEF_RE.test(lines[i] ?? "") || /^\s{2,}/.test(lines[i] ?? ""))) {
        refLines.push(lines[i] ?? "");
        i += 1;
      }
      html.push(renderRawBlockHtml("raw", refLines.join("\n")));
      continue;
    }

    // ATX heading
    const headingMatch = /^(#{1,6})\s+(.*)$/.exec(line);
    if (headingMatch) {
      const level = headingMatch[1]?.length ?? 1;
      const bodyText = headingMatch[2] ?? "";
      html.push(`<h${level}>${renderInlineMarkdownToHtml(bodyText)}</h${level}>`);
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(line)) {
      html.push("<hr>");
      i += 1;
      continue;
    }

    // GitHub Alert Callout (> [!NOTE] ...) -> lossless visual callout block
    if (ALERT_START_RE.test(line)) {
      const alertLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        alertLines.push(lines[i] ?? "");
        i += 1;
      }
      html.push(renderRawBlockHtml("callout", alertLines.join("\n")));
      continue;
    }

    // Blockquote
    if (/^\s*>\s?/.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i] ?? "")) {
        quoteLines.push((lines[i] ?? "").replace(/^\s*>\s?/, ""));
        i += 1;
      }
      html.push(`<blockquote>${markdownBodyToWysiwygHtml(quoteLines.join("\n"))}</blockquote>`);
      continue;
    }

    // Task checklist (- [ ] / - [x]), supporting nested indented task lists.
    if (TASK_ITEM_RE.test(line)) {
      const taskStack: number[] = [];
      const out: string[] = [];
      while (i < lines.length) {
        const m = TASK_ITEM_RE.exec(lines[i] ?? "");
        if (!m) break;
        const indent = m[1]?.length ?? 0;
        const checked = (m[2] ?? " ").toLowerCase() === "x";
        const content = m[3] ?? "";

        while (true) {
          const top = taskStack.at(-1);
          if (top === undefined || indent >= top) break;
          taskStack.pop();
          out.push("</li></ul>");
        }

        const top = taskStack.at(-1);
        const itemOpen = `<li data-type="taskItem" data-checked="${checked ? "true" : "false"}"><p>${renderInlineMarkdownToHtml(content)}</p>`;
        if (top === undefined || indent > top) {
          taskStack.push(indent);
          out.push(`<ul data-type="taskList">${itemOpen}`);
        } else {
          out.push(`</li>${itemOpen}`);
        }
        i += 1;
      }
      while (taskStack.length > 0) {
        taskStack.pop();
        out.push("</li></ul>");
      }
      html.push(out.join(""));
      continue;
    }

    // Unordered / Ordered list (supports nested lists via indentation and custom ol start)
    if (LIST_ITEM_RE.test(line)) {
      const stack: ListFrame[] = [];
      const out: string[] = [];
      while (i < lines.length) {
        const current = lines[i] ?? "";
        if (TASK_ITEM_RE.test(current)) break;
        const m = LIST_ITEM_RE.exec(current);
        if (!m) break;
        const indent = m[1]?.length ?? 0;
        const kind: "ul" | "ol" = m[2] ? "ul" : "ol";
        const startNum = m[3] ? Number.parseInt(m[3], 10) : 1;
        const openTag = kind === "ol" && Number.isFinite(startNum) && startNum !== 1 ? `<ol start="${startNum}">` : `<${kind}>`;
        const content = m[4] ?? "";

        while (true) {
          const top = stack.at(-1);
          if (!top || indent >= top.indent) break;
          stack.pop();
          out.push(`</li></${top.kind}>`);
        }

        const top = stack.at(-1);
        if (!top) {
          stack.push({ kind, indent });
          out.push(`${openTag}<li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (indent > top.indent) {
          stack.push({ kind, indent });
          out.push(`${openTag}<li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (top.kind !== kind) {
          stack.pop();
          out.push(`</li></${top.kind}>`);
          stack.push({ kind, indent });
          out.push(`${openTag}<li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else {
          out.push(`</li><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        }
        i += 1;
      }
      while (stack.length > 0) {
        const top = stack.pop();
        if (top) out.push(`</li></${top.kind}>`);
      }
      html.push(out.join(""));
      continue;
    }

    // Paragraph (join contiguous non-structural lines; always consume at least the first line)
    const paraLines: string[] = [];
    while (i < lines.length) {
      const current = lines[i] ?? "";
      if (
        paraLines.length > 0 &&
        (current.trim().length === 0 ||
          /^(?:`{3,}|~{3,})/.test(current.trimStart()) ||
          current.trim().startsWith("$$") ||
          isTableStart(lines, i) ||
          HTML_BLOCK_START_RE.test(current) ||
          REF_DEF_RE.test(current) ||
          /^(#{1,6})\s+/.test(current) ||
          /^\s*(?:---+|\*\*\*+|___+)\s*$/.test(current) ||
          /^\s*>\s?/.test(current) ||
          TASK_ITEM_RE.test(current) ||
          LIST_ITEM_RE.test(current))
      ) {
        break;
      }
      paraLines.push(current);
      i += 1;
    }
    html.push(`<p>${paraLines.map((l) => renderInlineMarkdownToHtml(l)).join("<br>")}</p>`);
  }

  return html.length > 0 ? html.join("") : "<p></p>";
}

function formatTextMarksWithoutLink(node: JSONContent): string {
  const raw = node.text ?? "";
  if (!node.marks || node.marks.length === 0) return raw;
  const hasCode = node.marks.some((m) => m.type === "code");
  let out = hasCode ? `\`${raw}\`` : raw;
  if (!hasCode) {
    for (const mark of node.marks) {
      if (mark.type === "bold") out = `**${out}**`;
      else if (mark.type === "italic") out = `*${out}*`;
      else if (mark.type === "strike") out = `~~${out}~~`;
    }
  }
  return out;
}

function getLinkHref(node: JSONContent): string | null {
  if (node.type !== "text" || !node.marks) return null;
  const linkMark = node.marks.find((m) => m.type === "link");
  const href = linkMark?.attrs?.href;
  return typeof href === "string" && href.length > 0 ? href : null;
}

function serializeInline(nodes: readonly JSONContent[] | undefined): string {
  if (!nodes || nodes.length === 0) return "";
  const parts: string[] = [];
  let idx = 0;
  while (idx < nodes.length) {
    const node = nodes[idx];
    if (!node) break;
    const linkHref = getLinkHref(node);
    if (linkHref !== null) {
      const inner: string[] = [];
      while (idx < nodes.length) {
        const cur = nodes[idx];
        if (!cur || getLinkHref(cur) !== linkHref) break;
        inner.push(formatTextMarksWithoutLink(cur));
        idx += 1;
      }
      parts.push(`[${inner.join("")}](${linkHref})`);
      continue;
    }
    if (node.type === "hardBreak") {
      parts.push("\n");
    } else if (node.type === "rawInlineMarkdown") {
      parts.push(typeof node.attrs?.raw === "string" ? node.attrs.raw : "");
    } else if (node.type === "text") {
      parts.push(formatTextMarksWithoutLink(node));
    } else {
      parts.push(serializeInline(node.content));
    }
    idx += 1;
  }
  return parts.join("");
}

function serializeList(node: JSONContent, depth: number): string {
  const ordered = node.type === "orderedList";
  const items = node.content ?? [];
  const start = typeof node.attrs?.start === "number" ? node.attrs.start : 1;
  const lines: string[] = [];
  items.forEach((item, index) => {
    const prefix = `${"  ".repeat(depth)}${ordered ? `${start + index}.` : "-"} `;
    const children = item.content ?? [];
    let firstWritten = false;
    for (const child of children) {
      if (child.type === "paragraph") {
        const text = serializeInline(child.content);
        if (!firstWritten) {
          lines.push(`${prefix}${text}`);
          firstWritten = true;
        } else {
          lines.push(`${"  ".repeat(depth + 1)}${text}`);
        }
      } else if (child.type === "bulletList" || child.type === "orderedList") {
        if (!firstWritten) {
          lines.push(prefix.trimEnd());
          firstWritten = true;
        }
        lines.push(serializeList(child, depth + 1));
      } else {
        const block = serializeBlock(child, depth + 1);
        if (block.length > 0) {
          if (!firstWritten) {
            lines.push(`${prefix}${block}`);
            firstWritten = true;
          } else {
            lines.push(block);
          }
        }
      }
    }
    if (!firstWritten) {
      lines.push(prefix.trimEnd());
    }
  });
  return lines.join("\n");
}

function serializeTaskList(node: JSONContent, depth = 0): string {
  const items = node.content ?? [];
  const lines: string[] = [];
  for (const item of items) {
    const checked = item.attrs?.checked === true;
    const prefix = `${"  ".repeat(depth)}- [${checked ? "x" : " "}] `;
    const children = item.content ?? [];
    let firstWritten = false;
    for (const child of children) {
      if (child.type === "paragraph") {
        const text = serializeInline(child.content);
        if (!firstWritten) {
          lines.push(`${prefix}${text}`);
          firstWritten = true;
        } else {
          lines.push(`${"  ".repeat(depth + 1)}${text}`);
        }
      } else if (child.type === "taskList") {
        if (!firstWritten) {
          lines.push(prefix.trimEnd());
          firstWritten = true;
        }
        lines.push(serializeTaskList(child, depth + 1));
      } else if (child.type === "bulletList" || child.type === "orderedList") {
        if (!firstWritten) {
          lines.push(prefix.trimEnd());
          firstWritten = true;
        }
        lines.push(serializeList(child, depth + 1));
      } else {
        const block = serializeBlock(child, depth + 1);
        if (block.length > 0) {
          if (!firstWritten) {
            lines.push(`${prefix}${block}`);
            firstWritten = true;
          } else {
            lines.push(
              block
                .split("\n")
                .map((l) => `${"  ".repeat(depth + 1)}${l}`)
                .join("\n"),
            );
          }
        }
      }
    }
    if (!firstWritten) {
      lines.push(prefix.trimEnd());
    }
  }
  return lines.join("\n");
}

function serializeBlock(node: JSONContent, depth = 0): string {
  switch (node.type) {
    case "rawMarkdownBlock":
      return typeof node.attrs?.raw === "string" ? node.attrs.raw : "";
    case "heading": {
      const level = Math.max(1, Math.min(6, Number(node.attrs?.level ?? 1)));
      return `${"#".repeat(level)} ${serializeInline(node.content)}`;
    }
    case "paragraph":
      return serializeInline(node.content);
    case "bulletList":
    case "orderedList":
      return serializeList(node, depth);
    case "taskList":
      return serializeTaskList(node, depth);
    case "blockquote": {
      const inner = (node.content ?? [])
        .map((child) => serializeBlock(child, depth))
        .filter((part) => part.length > 0)
        .join("\n\n");
      return inner
        .split("\n")
        .map((line) => (line.length > 0 ? `> ${line}` : ">"))
        .join("\n");
    }
    case "codeBlock": {
      const lang = typeof node.attrs?.language === "string" ? node.attrs.language : "";
      const text = (node.content ?? []).map((n) => n.text ?? "").join("");
      let maxRun = 2;
      for (const m of text.matchAll(/`+/g)) {
        if (m[0].length > maxRun) maxRun = m[0].length;
      }
      const fence = "`".repeat(maxRun + 1);
      return `${fence}${lang}\n${text}\n${fence}`;
    }
    case "horizontalRule":
      return "---";
    default:
      return serializeInline(node.content);
  }
}

/** Convert TipTap 3 JSON document back to Markdown, restoring frontmatter and original line endings. */
export function wysiwygDocToMarkdown(doc: JSONContent, envelope?: Pick<MarkdownEnvelope, "frontmatter" | "eol" | "hasTrailingNewline">): string {
  const blocks = (doc.content ?? []).map((node) => serializeBlock(node));
  while (blocks.length > 0 && blocks[blocks.length - 1] === "") {
    blocks.pop();
  }
  const body = blocks.join("\n\n");
  const frontmatter = envelope?.frontmatter ?? "";
  let combined = frontmatter
    ? body
      ? `${frontmatter}${frontmatter.endsWith("\n") ? "" : "\n"}${body}`
      : frontmatter
    : body;
  if (combined.length > 0 && (envelope?.hasTrailingNewline ?? true) && !combined.endsWith("\n")) {
    combined += "\n";
  }
  if (envelope?.eol === "\r\n") {
    combined = combined.replace(/\n/g, "\r\n");
  }
  return combined;
}
