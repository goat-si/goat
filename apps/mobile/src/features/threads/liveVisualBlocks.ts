// Fenced live visuals in assistant Markdown (`live-html`, `chart-json`), split out of the text ahead of the native
// Markdown renderer. Pure, so a bot bubble can ask whether it holds one without loading the renderer.
import type { LiveVisualMode } from "./LiveVisualWebView";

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
    };

const LIVE_VISUAL_QUICK_CHECK = /live-html|chart-json/i;
const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})([^\r\n]*)$/;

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

function parseLiveVisualMeta(meta: string): {
  readonly mode: LiveVisualMode;
  readonly compact: boolean;
  readonly title?: string | undefined;
} {
  const mode: LiveVisualMode = /(?:^|\s)(?:wide|mode=wide)(?=\s|$)/i.test(meta)
    ? "wide"
    : "inline";
  const compact = /(?:^|\s)(?:density=)?compact(?=\s|$)/i.test(meta);
  const titleMatch = /(?:^|\s)title=(?:"([^"]+)"|'([^']+)')/i.exec(meta);
  const title = (titleMatch?.[1] ?? titleMatch?.[2])?.trim();
  return title ? { mode, compact, title } : { mode, compact };
}

/**
 * Extracts fenced `live-html` and `chart-json` blocks (both streaming/unclosed and closed)
 * ahead of `SelectableMarkdownText` while respecting outer code fences and preserving exact
 * `sourceOffset`s so native text selection and streaming React keys remain stable.
 */
export function splitLiveVisualBlocks(
  markdown: string,
  streaming = false,
): ReadonlyArray<LiveVisualBlockSegment> {
  if (!LIVE_VISUAL_QUICK_CHECK.test(markdown)) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  const segments: LiveVisualBlockSegment[] = [];
  let cursor = 0;
  let markdownStart = 0;
  let outerFenceChar: "`" | "~" | null = null;
  let outerFenceLen = 0;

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

    const openMatch = FENCE_OPEN_RE.exec(line);
    if (!openMatch) {
      cursor = nextCursor;
      continue;
    }

    const fence = openMatch[1]!;
    const fenceChar = fence[0] as "`" | "~";
    const info = (openMatch[2] ?? "").trim();
    // CommonMark forbids backticks in a backtick fence's info string.
    if (fenceChar === "`" && info.includes("`")) {
      cursor = nextCursor;
      continue;
    }

    const firstSpace = info.search(/\s/);
    const lang = (firstSpace === -1 ? info : info.slice(0, firstSpace)).toLowerCase();
    if (lang !== "live-html" && lang !== "chart-json") {
      outerFenceChar = fenceChar;
      outerFenceLen = fence.length;
      cursor = nextCursor;
      continue;
    }

    const meta = firstSpace === -1 ? "" : info.slice(firstSpace + 1).trim();
    const { mode, compact, title } = parseLiveVisualMeta(meta);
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
    if (lang === "chart-json") {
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
