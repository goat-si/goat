// Fenced live visuals in assistant Markdown (`live-html`, `chart-json`, `genui`, `interactive-card`), split out of
// the text ahead of the native Markdown renderer. Pure, so a bot bubble can ask whether it holds one without loading
// the renderer.
import { parseLiveVisualFenceMeta } from "@goat2/client";
import type { LiveVisualMode } from "./LiveVisualWebView";
import { parseFenceOpenerLine } from "@goat2/client/fence-opener";

export type LiveVisualBlockSegment =
  | {
      readonly kind: "markdown";
      readonly markdown: string;
      readonly sourceOffset: number;
    }
  | {
      readonly kind: "live-html";
      readonly html: string;
      readonly mode: LiveVisualMode;
      readonly compact?: boolean | undefined;
      readonly title?: string | undefined;
      readonly closed: boolean;
      readonly isFinal: boolean;
      readonly sourceOffset: number;
    }
  | {
      readonly kind: "chart-json";
      readonly rawJson: string;
      readonly title?: string | undefined;
      readonly closed: boolean;
      readonly isFinal: boolean;
      readonly sourceOffset: number;
    }
  | {
      readonly kind: "genui";
      readonly code: string;
      readonly language: "genui" | "interactive-card";
      readonly title?: string | undefined;
      readonly closed: boolean;
      readonly isFinal: boolean;
      readonly sourceOffset: number;
    };

export const MAX_GENUI_CARDS_PER_MESSAGE = 8;
export const MAX_GENUI_SOURCE_BYTES_PER_MESSAGE = 262_144;

/** GenUI cards (and UTF-8 source bytes) a message may still render; the rest stay code blocks. */
export interface GenUiBudget {
  readonly cards: number;
  readonly bytes: number;
}

/** A whole message's GenUI budget. */
export const GENUI_MESSAGE_BUDGET: GenUiBudget = {
  cards: MAX_GENUI_CARDS_PER_MESSAGE,
  bytes: MAX_GENUI_SOURCE_BYTES_PER_MESSAGE,
};

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).byteLength;
}

/**
 * The budget left after `markdown`'s cards. A message split into pieces (artifact templates,
 * details folds, streaming chunks) hands each later piece only what the earlier ones left.
 */
export function genUiBudgetAfter(
  markdown: string,
  budget: GenUiBudget,
  streaming = false,
): GenUiBudget {
  let { cards, bytes } = budget;
  for (const segment of splitLiveVisualBlocks(markdown, streaming, budget)) {
    if (segment.kind !== "genui") continue;
    cards -= 1;
    bytes -= utf8Bytes(segment.code);
  }
  return { cards, bytes };
}

/**
 * A fenced code block that `code` cannot close early: the fence is longer than any backtick run
 * inside it, so nothing after a run of backticks in the source renders as Markdown (links, images).
 */
export function fencedCodeBlock(language: string, code: string): string {
  let longest = 0;
  for (const run of code.match(/`+/g) ?? []) longest = Math.max(longest, run.length);
  const fence = "`".repeat(Math.max(3, longest + 1));
  const info = language.replace(/[`\r\n]/g, "");
  return `${fence}${info}\n${code}\n${fence}`;
}

const LIVE_VISUAL_QUICK_CHECK = /live-html|chart-json|genui|interactive-card/i;

function isClosingFenceLine(line: string, fenceChar: "`" | "~", minLen: number): boolean {
  const len = line.length;
  let idx = 0;
  // CommonMark allows 0-3 leading ASCII spaces (never a leading tab).
  while (idx < len && idx < 3 && line.charCodeAt(idx) === 0x20) {
    idx += 1;
  }
  const fenceCode = fenceChar.charCodeAt(0);
  let fenceCount = 0;
  while (idx < len && line.charCodeAt(idx) === fenceCode) {
    fenceCount += 1;
    idx += 1;
  }
  if (fenceCount < minLen) {
    return false;
  }
  while (idx < len) {
    const code = line.charCodeAt(idx);
    if (code !== 0x20 && code !== 0x09) {
      return false;
    }
    idx += 1;
  }
  return true;
}

/**
 * Extracts fenced live visual and GenUI blocks (both streaming/unclosed and closed)
 * ahead of `SelectableMarkdownText` while respecting outer code fences and preserving exact
 * `sourceOffset`s so native text selection and streaming React keys remain stable.
 */
export function splitLiveVisualBlocks(
  markdown: string,
  streaming = false,
  budget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): ReadonlyArray<LiveVisualBlockSegment> {
  if (!LIVE_VISUAL_QUICK_CHECK.test(markdown)) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  const segments: LiveVisualBlockSegment[] = [];
  let cursor = 0;
  let markdownStart = 0;
  let outerFenceChar: "`" | "~" | null = null;
  let outerFenceLen = 0;
  let genUiCardCount = 0;
  let genUiSourceBytes = 0;

  while (cursor < markdown.length) {
    const lineStart = cursor;
    const newlineIdx = markdown.indexOf("\n", cursor);
    const lineEnd = newlineIdx === -1 ? markdown.length : newlineIdx;
    const nextCursor = newlineIdx === -1 ? markdown.length : newlineIdx + 1;
    const rawLine = markdown.slice(lineStart, lineEnd);
    const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;

    if (outerFenceChar !== null) {
      if (isClosingFenceLine(line, outerFenceChar, outerFenceLen)) {
        outerFenceChar = null;
        outerFenceLen = 0;
      }
      cursor = nextCursor;
      continue;
    }

    const openMatch = parseFenceOpenerLine(line, { forbiddenInInfo: "\r\n" });
    if (!openMatch) {
      cursor = nextCursor;
      continue;
    }

    const fence = openMatch.fence;
    const fenceChar = fence[0] as "`" | "~";
    const info = openMatch.info.trim();
    // CommonMark forbids backticks in a backtick fence's info string.
    if (fenceChar === "`" && info.includes("`")) {
      cursor = nextCursor;
      continue;
    }

    const firstSpace = info.search(/\s/);
    const lang = (firstSpace === -1 ? info : info.slice(0, firstSpace)).toLowerCase();
    if (lang !== "live-html" && lang !== "chart-json" && lang !== "genui" && lang !== "interactive-card") {
      outerFenceChar = fenceChar;
      outerFenceLen = fence.length;
      cursor = nextCursor;
      continue;
    }

    const meta = firstSpace === -1 ? "" : info.slice(firstSpace + 1).trim();
    // The one @goat2/client reader the web's ChatMarkdown uses too (a bare title=Report counts).
    const { mode, compact, title } = parseLiveVisualFenceMeta(meta);
    const bodyStart = nextCursor;
    let bodyEnd = markdown.length;
    let closed = false;
    let scan = bodyStart;

    while (scan < markdown.length) {
      const scanLineStart = scan;
      const scanNewline = markdown.indexOf("\n", scan);
      const scanLineEnd = scanNewline === -1 ? markdown.length : scanNewline;
      const scanNext = scanNewline === -1 ? markdown.length : scanNewline + 1;
      const scanRaw = markdown.slice(scanLineStart, scanLineEnd);
      const scanLine = scanRaw.endsWith("\r") ? scanRaw.slice(0, -1) : scanRaw;
      if (isClosingFenceLine(scanLine, fenceChar, fence.length)) {
        bodyEnd = scanLineStart;
        closed = true;
        scan = scanNext;
        break;
      }
      scan = scanNext;
    }

    if (lineStart > markdownStart) {
      segments.push({
        kind: "markdown",
        markdown: markdown.slice(markdownStart, lineStart),
        sourceOffset: markdownStart,
      });
    }

    const body = markdown.slice(bodyStart, bodyEnd).replace(/\r?\n$/, "");
    if (lang === "genui" || lang === "interactive-card") {
      const sourceBytes = utf8Bytes(body);
      const capped =
        genUiCardCount >= budget.cards || genUiSourceBytes + sourceBytes > budget.bytes;
      if (capped) {
        segments.push({
          kind: "markdown",
          markdown: markdown.slice(lineStart, scan),
          sourceOffset: lineStart,
        });
      } else {
        genUiCardCount += 1;
        genUiSourceBytes += sourceBytes;
        segments.push({
          kind: "genui",
          code: body,
          language: lang,
          ...(title ? { title } : {}),
          closed,
          isFinal: closed || !streaming,
          sourceOffset: lineStart,
        });
      }
    } else if (lang === "chart-json") {
      segments.push({
        kind: "chart-json",
        rawJson: body,
        ...(title ? { title } : {}),
        closed,
        isFinal: closed || !streaming,
        sourceOffset: lineStart,
      });
    } else {
      segments.push({
        kind: "live-html",
        html: body,
        mode,
        ...(compact ? { compact: true } : {}),
        ...(title ? { title } : {}),
        closed,
        isFinal: closed || !streaming,
        sourceOffset: lineStart,
      });
    }

    markdownStart = scan;
    cursor = scan;
  }

  if (segments.length === 0) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  if (markdownStart < markdown.length) {
    segments.push({
      kind: "markdown",
      markdown: markdown.slice(markdownStart),
      sourceOffset: markdownStart,
    });
  }

  return segments;
}
