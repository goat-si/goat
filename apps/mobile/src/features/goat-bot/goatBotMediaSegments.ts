import { classifyMarkdownImageSource, expandHomeWithCwd, isHomeRelativePath } from "@goat2/client";
import { splitFilePathPosition } from "@goat2/client/file-links";
import { parseMarkdownFileLink } from "@goat2/client/markdown-links";
import { audioMimeTypeFromExtension, mediaMimeTypeFromExtension } from "@goat2/client/media-preview";
import { mediaFileReference, mediaReferenceFileName, mediaUrlReference } from "@goat2/client-runtime/media-reference";

import {
  markdownReferenceDefinitions,
  normalizedMarkdown,
  parseMarkdownDocument,
  withReferenceDefinitions,
  type MarkdownNode,
} from "../../lib/markdownDocument";
import { DOCUMENT_MIME_TYPES } from "../../lib/markdownMedia";

export type GoatBotMediaSegment =
  | { readonly kind: "markdown"; readonly markdown: string; readonly sourceOffset: number }
  | {
      readonly kind: "media";
      readonly href: string;
      readonly alt: string | null;
      readonly title: string | null;
      readonly sourceOffset: number;
    };

interface DefinitionEntry {
  readonly url: string;
  readonly title: string | null;
}

interface ExtractedMedia {
  readonly start: number;
  readonly end: number;
  readonly href: string;
  readonly alt: string | null;
  readonly title: string | null;
}

interface SourceEdit {
  readonly start: number;
  readonly end: number;
  readonly replacement: string;
}

const ATOMIC_WRAPPER_TYPES = new Set([
  "table",
  "tableRow",
  "tableCell",
  "link",
  "linkReference",
  "strong",
  "emphasis",
  "delete",
  "heading",
]);

const FORMATTING_WRAPPER_TYPES = new Set(["strong", "emphasis", "delete"]);

/**
 * True when an image/video embed href should render via our media renderer (image, video, audio, or
 * blocked/unavailable fallback) rather than staying as an inline document/file link via
 * `markdownFileEmbedLabel`.
 */
function isInlineMediaEmbedHref(href: string, workspaceRoot: string | null | undefined): boolean {
  if (parseMarkdownFileLink(href)?.line !== undefined) return false;
  const effectiveHref = isHomeRelativePath(href) ? expandHomeWithCwd(href, workspaceRoot) : href;
  const classified = classifyMarkdownImageSource(effectiveHref, workspaceRoot ?? null);
  if (classified._tag === "Blocked") return true;
  const path =
    classified._tag === "Direct" ? classified.uri : splitFilePathPosition(classified.path).path;
  const reference =
    classified._tag === "Direct"
      ? mediaUrlReference(path)
      : mediaFileReference(path, workspaceRoot ?? undefined);
  const name = reference && mediaReferenceFileName(reference);
  const dot = name ? name.lastIndexOf(".") : -1;
  const extension = dot >= 0 && name ? name.slice(dot).toLowerCase() : "";
  const isFile = classified._tag === "WorkspaceFile" || /^\.[a-z0-9]+$/i.test(extension);
  if (
    name &&
    isFile &&
    mediaMimeTypeFromExtension(extension) === null &&
    audioMimeTypeFromExtension(extension) === null &&
    (classified._tag !== "Direct" || Object.hasOwn(DOCUMENT_MIME_TYPES, extension))
  ) {
    return false;
  }
  return true;
}

function resolveMediaNode(
  node: MarkdownNode,
  definitions: ReadonlyMap<string, DefinitionEntry>,
  workspaceRoot: string | null | undefined,
): ExtractedMedia | null {
  if (node.type !== "image" && node.type !== "imageReference") return null;
  const def =
    node.type === "imageReference" ? definitions.get(node.identifier.toUpperCase()) : undefined;
  const href = node.type === "image" ? node.url : def?.url;
  const start = node.position?.start.offset;
  const end = node.position?.end.offset;
  if (
    href === undefined ||
    start === undefined ||
    end === undefined ||
    !isInlineMediaEmbedHref(href, workspaceRoot)
  ) {
    return null;
  }
  const title = node.type === "image" ? (node.title ?? null) : (def?.title ?? null);
  return {
    start,
    end,
    href,
    alt: node.alt || null,
    title,
  };
}

function escapeLinkLabel(text: string): string {
  return text.replace(/[\\[\]]/g, "\\$&").replace(/\s+/g, " ").trim();
}

function escapeTableCell(text: string): string {
  return text.replace(/\|/g, "\\|").replace(/\s+/g, " ").trim();
}

/** True when a subtree has visible content other than extracted inline media embeds. */
function hasNonMediaContent(
  node: MarkdownNode,
  definitions: ReadonlyMap<string, DefinitionEntry>,
  workspaceRoot: string | null | undefined,
): boolean {
  if (resolveMediaNode(node, definitions, workspaceRoot) !== null) return false;
  if (node.type === "text") return node.value.trim().length > 0;
  if (node.type === "inlineCode" || node.type === "code" || node.type === "html") {
    return node.value.trim().length > 0;
  }
  if (node.type === "image" || node.type === "imageReference") {
    // Non-media file embed (e.g. .pdf) stays visible as a file link.
    return true;
  }
  if (node.type === "break" || node.type === "thematicBreak") return false;
  if ("children" in node) {
    return node.children.some((child) => hasNonMediaContent(child, definitions, workspaceRoot));
  }
  return false;
}

function applySourceEdits(source: string, rangeStart: number, rangeEnd: number, edits: ReadonlyArray<SourceEdit>): string {
  if (edits.length === 0) return source.slice(rangeStart, rangeEnd);
  const sorted = [...edits].sort((a, b) => a.start - b.start);
  const parts: string[] = [];
  let cursor = rangeStart;
  for (const edit of sorted) {
    if (edit.start < cursor || edit.end > rangeEnd) continue;
    if (edit.start > cursor) parts.push(source.slice(cursor, edit.start));
    parts.push(edit.replacement);
    cursor = edit.end;
  }
  if (cursor < rangeEnd) parts.push(source.slice(cursor, rangeEnd));
  return parts.join("");
}

/**
 * Splits a GOAT Bot Markdown fragment into alternating prose and media segments so every inline
 * image/video (standalone paragraph, single-newline mixed paragraph, inline text, emphasis/links,
 * table cells, list items, blockquotes, `<img>`, or `<video>`) renders through `renderImage` instead
 * of falling back to native inline `ImageSpan` blank placeholders or link-only video degradation.
 */
export function splitGoatBotMediaSegments(
  markdown: string,
  workspaceRoot: string | null | undefined = null,
): ReadonlyArray<GoatBotMediaSegment> {
  if (!markdown.includes("![") && !/<(?:img|video)\b/i.test(markdown)) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }
  // Use the exact normalized string that parseMarkdownDocument parses so AST offsets match slices.
  const normalized = normalizedMarkdown(markdown);
  const source = normalized.startsWith("\uFEFF") ? normalized.slice(1) : normalized;
  const root = parseMarkdownDocument(source);
  const definitions = new Map<string, DefinitionEntry>();
  const collectDefinitions = (node: MarkdownNode) => {
    if (node.type === "definition") {
      const id = node.identifier.toUpperCase();
      if (!definitions.has(id)) {
        definitions.set(id, { url: node.url, title: node.title ?? null });
      }
    }
    if ("children" in node) node.children.forEach(collectDefinitions);
  };
  collectDefinitions(root);

  const directSplits: ExtractedMedia[] = [];
  const edits: SourceEdit[] = [];
  const deferredMedia: ExtractedMedia[] = [];

  const collectInsideAtomic = (
    node: MarkdownNode,
    context: {
      readonly inTableCell: boolean;
      readonly linkFallbackUrl: string | null;
      readonly linkNeedsLabel: boolean;
    },
  ): boolean => {
    const media = resolveMediaNode(node, definitions, workspaceRoot);
    if (media !== null) {
      deferredMedia.push(media);
      let replacement = "";
      if (context.linkNeedsLabel) {
        const label = escapeLinkLabel(media.alt ?? context.linkFallbackUrl ?? "");
        replacement = context.inTableCell ? escapeTableCell(label) || " " : label;
      } else if (context.inTableCell) {
        replacement = media.alt ? escapeTableCell(media.alt) : " ";
      }
      edits.push({ start: media.start, end: media.end, replacement });
      return context.linkNeedsLabel;
    }

    if (
      (FORMATTING_WRAPPER_TYPES.has(node.type) || node.type === "heading") &&
      !hasNonMediaContent(node, definitions, workspaceRoot) &&
      !context.linkNeedsLabel
    ) {
      // Strip formatting/heading wrappers that contain only extracted media so empty `****` or `#` never leaks.
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      const collectMediaOnly = (inner: MarkdownNode) => {
        const innerMedia = resolveMediaNode(inner, definitions, workspaceRoot);
        if (innerMedia !== null) {
          deferredMedia.push(innerMedia);
          return;
        }
        if ("children" in inner) inner.children.forEach(collectMediaOnly);
      };
      const beforeCount = deferredMedia.length;
      collectMediaOnly(node);
      if (deferredMedia.length > beforeCount && start !== undefined && end !== undefined) {
        edits.push({
          start,
          end,
          replacement: context.inTableCell ? " " : "",
        });
        return false;
      }
    }

    if (node.type === "link" || node.type === "linkReference") {
      const linkUrl =
        node.type === "link"
          ? node.url
          : (definitions.get(node.identifier.toUpperCase())?.url ?? null);
      const hasOtherText = hasNonMediaContent(node, definitions, workspaceRoot);
      let usedLinkLabel = false;
      for (const child of node.children) {
        if (
          collectInsideAtomic(child, {
            inTableCell: context.inTableCell,
            linkFallbackUrl: linkUrl,
            linkNeedsLabel: !hasOtherText && !usedLinkLabel,
          })
        ) {
          usedLinkLabel = true;
        }
      }
      return false;
    }

    const nextTableCell = context.inTableCell || node.type === "tableCell";
    let used = false;
    if ("children" in node) {
      for (const child of node.children) {
        if (
          collectInsideAtomic(child, {
            inTableCell: nextTableCell,
            linkFallbackUrl: context.linkFallbackUrl,
            linkNeedsLabel: context.linkNeedsLabel && !used,
          })
        ) {
          used = true;
        }
      }
    }
    return used;
  };

  const visit = (node: MarkdownNode, inListOrQuote: boolean) => {
    const media = resolveMediaNode(node, definitions, workspaceRoot);
    if (media !== null) {
      const restOfLine = source.slice(media.end).split(/\r?\n/, 1)[0] ?? "";
      if (inListOrQuote && restOfLine.trim().length > 0) {
        deferredMedia.push(media);
        edits.push({ start: media.start, end: media.end, replacement: "" });
        return;
      }
      directSplits.push(media);
      return;
    }
    if (ATOMIC_WRAPPER_TYPES.has(node.type)) {
      collectInsideAtomic(node, {
        inTableCell: node.type === "tableCell",
        linkFallbackUrl: null,
        linkNeedsLabel: false,
      });
      return;
    }
    const nextInListOrQuote =
      inListOrQuote || node.type === "list" || node.type === "listItem" || node.type === "blockquote";
    if ("children" in node) {
      for (const child of node.children) visit(child, nextInListOrQuote);
    }
  };
  visit(root, false);

  if (directSplits.length === 0 && deferredMedia.length === 0) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  const definitionLines = markdownReferenceDefinitions(source);
  const segments: GoatBotMediaSegment[] = [];
  let cursor = 0;

  const pushProseAndDeferred = (rangeStart: number, rangeEnd: number) => {
    const rangeEdits = edits.filter((e) => e.start >= rangeStart && e.end <= rangeEnd);
    const raw = applySourceEdits(source, rangeStart, rangeEnd, rangeEdits);
    // Strip a dangling empty list bullet or quote marker left right before an extracted media line.
    const cleaned = raw
      .replace(/(?:^|\n)[ \t]*(?:[-*+]|\d{1,9}[.)]|>)[ \t]*$/u, "")
      .trim();
    if (cleaned.length > 0) {
      const withDefs = withReferenceDefinitions(cleaned, definitionLines);
      // Skip fragments that contain only reference definitions and render no visible text.
      const parsed = parseMarkdownDocument(withDefs);
      if (!parsed.children.every((child) => child.type === "definition")) {
        segments.push({ kind: "markdown", markdown: withDefs, sourceOffset: rangeStart });
      }
    }
    for (const item of deferredMedia) {
      if (item.start >= rangeStart && item.end <= rangeEnd) {
        segments.push({
          kind: "media",
          href: item.href,
          alt: item.alt,
          title: item.title,
          sourceOffset: item.start,
        });
      }
    }
  };

  for (const span of directSplits) {
    if (span.start > cursor) {
      pushProseAndDeferred(cursor, span.start);
    }
    segments.push({
      kind: "media",
      href: span.href,
      alt: span.alt,
      title: span.title,
      sourceOffset: span.start,
    });
    cursor = span.end;
  }
  if (cursor < source.length) {
    pushProseAndDeferred(cursor, source.length);
  }

  return segments.length > 0 ? segments : [{ kind: "markdown", markdown, sourceOffset: 0 }];
}
