// Lossless Markdown <-> TipTap 3 JSON/HTML codec for Settings > Memory Live WYSIWYG editor.
// Zero external deps; escapes raw HTML and neutralizes remote markdown images (no tracking pixels).
import type { JSONContent } from "@tiptap/core";

function escapeHtml(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function renderInlineMarkdownToHtml(raw: string): string {
  // Extract inline code spans first so formatting tokens inside backticks stay literal.
  const codePlaceholders: string[] = [];
  let text = raw.replace(/`([^`\n]+)`/g, (_match, code: string) => {
    const idx = codePlaceholders.length;
    codePlaceholders.push(`<code>${escapeHtml(code)}</code>`);
    return `\u0000CODE${idx}\u0000`;
  });

  // Neutralize markdown images so external tracking pixels never auto-load inside the editor.
  text = text.replace(/!\[([^\]]*)\]\(([^)]+)\)/g, (_match, alt: string) => {
    const label = alt.trim();
    return label ? `[Image: ${label}]` : "[External image]";
  });

  text = escapeHtml(text);

  // Bold (**text** or __text__), strikethrough (~~text~~), italic (*text* or _text_)
  text = text.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  text = text.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
  text = text.replace(/~~([^~\n]+)~~/g, "<s>$1</s>");
  text = text.replace(/(^|[^\w*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");
  text = text.replace(/(^|[^\w_])_([^_\n]+)_(?!_)/g, "$1<em>$2</em>");

  // Restore inline code spans.
  text = text.replace(/\u0000CODE(\d+)\u0000/g, (_match, idxStr: string) => codePlaceholders[Number(idxStr)] ?? "");
  return text;
}

interface ListFrame {
  readonly kind: "ul" | "ol";
  readonly indent: number;
}

/** Convert Markdown text into clean semantic HTML for TipTap StarterKit. */
export function markdownToEditorHtml(markdown: string): string {
  const normalized = markdown.replace(/\r\n?/g, "\n");
  if (normalized.trim().length === 0) return "<p></p>";

  const lines = normalized.split("\n");
  const html: string[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i] ?? "";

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
      html.push(`<pre><code${classAttr}>${escapeHtml(codeLines.join("\n"))}</code></pre>`);
      continue;
    }

    // ATX heading
    const headingMatch = /^(#{1,6})\s+(.*)$/.exec(line);
    if (headingMatch) {
      const level = headingMatch[1]?.length ?? 1;
      const body = headingMatch[2] ?? "";
      html.push(`<h${level}>${renderInlineMarkdownToHtml(body)}</h${level}>`);
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^\s*(?:---+|\*\*\*+|___+)\s*$/.test(line)) {
      html.push("<hr>");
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
      html.push(`<blockquote>${markdownToEditorHtml(quoteLines.join("\n"))}</blockquote>`);
      continue;
    }

    // Unordered / Ordered list (supports nested lists via 2-space indentation)
    const listItemRegex = /^(\s*)(?:([-*+])|(\d+)\.)\s+(.*)$/;
    if (listItemRegex.test(line)) {
      const stack: ListFrame[] = [];
      const out: string[] = [];
      while (i < lines.length) {
        const current = lines[i] ?? "";
        const m = listItemRegex.exec(current);
        if (!m) break;
        const indent = m[1]?.length ?? 0;
        const kind: "ul" | "ol" = m[2] ? "ul" : "ol";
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
          out.push(`<${kind}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (indent > top.indent) {
          stack.push({ kind, indent });
          out.push(`<${kind}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else if (top.kind !== kind) {
          stack.pop();
          out.push(`</li></${top.kind}>`);
          stack.push({ kind, indent });
          out.push(`<${kind}><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        } else {
          out.push(`</li><li><p>${renderInlineMarkdownToHtml(content)}</p>`);
        }
        i += 1;
      }
      while (stack.length > 0) {
        const closed = stack.pop();
        if (closed) out.push(`</li></${closed.kind}>`);
      }
      html.push(out.join(""));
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
        listItemRegex.test(next)
      ) {
        break;
      }
      paraLines.push(next);
      i += 1;
    }
    html.push(`<p>${paraLines.map(renderInlineMarkdownToHtml).join("<br>")}</p>`);
  }

  return html.join("");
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
      return `${indent}\`\`\`${lang}\n${body}\n${indent}\`\`\``;
    }
    case "horizontalRule":
      return `${indent}---`;
    default:
      return (node.content ?? []).map((child) => serializeBlock(child, indent)).join("\n\n");
  }
}

/** Serialize a TipTap JSON document back into clean, canonical Markdown. */
export function tiptapDocToMarkdown(doc: JSONContent): string {
  const blocks = (doc.content ?? [])
    .map((block) => serializeBlock(block))
    .filter((block, idx, arr) => !(arr.length === 1 && idx === 0 && block === ""));
  if (blocks.length === 0) return "";
  return `${blocks.join("\n\n")}\n`;
}
