// Unified long-text paste classification, .txt attachment chip metadata, and 1-click reverse-state inline unwrap
// shared across Web, Desktop, and Mobile. Pure ESNext (no DOM, React, Electron, or React Native dependencies).
import { cyrb53 } from "./composerAttachmentPolicy.ts";
import { utf8Length } from "./terminalChatBridge.ts";

export const COMPOSER_PASTE_COLLAPSE_MIN_BYTES = 5 * 1024;
export const COMPOSER_PASTE_COLLAPSE_MIN_LINES = 25;
export const COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS = 25_000;
export const COMPOSER_PASTE_MAX_INPUT_CHARS = 120_000;
export const COMPOSER_PASTE_PREVIEW_MAX_CHARS = 120;
export const COMPOSER_DRAFT_NEAR_LIMIT_CHARS = 96_000;

export type ComposerPasteDisposition = "attachment" | "inline";

export type ComposerPasteDispositionReason =
  | "manual_bypass"
  | "empty"
  | "attachments_unavailable"
  | "single_url"
  | "inside_code_block"
  | "below_threshold"
  | "byte_threshold"
  | "line_threshold"
  | "input_limit"
  | "input_limit_unavailable";

export interface ComposerPasteClassification {
  readonly disposition: ComposerPasteDisposition;
  readonly reason: ComposerPasteDispositionReason;
  readonly sanitizedText: string;
  readonly strippedHiddenChars: number;
  readonly byteLength: number;
  readonly charCount: number;
  readonly lineCount: number;
  readonly exceedsInputLimit: boolean;
}

export interface PastedTextChipMeta {
  readonly fileName: string;
  readonly byteLength: number;
  readonly charCount: number;
  readonly lineCount: number;
  readonly preview: string;
  readonly estimatedTokens: number;
  readonly contentHash: string;
  readonly canInlineUnwrap: boolean;
}

export type UnwrapPastedTextResult =
  | { readonly ok: true; readonly text: string; readonly cursor: number }
  | { readonly ok: false; readonly reason: "too_large_for_inline" | "exceeds_input_limit" };

// Bidi overrides/isolates and Unicode Tags block (invisible prompt-injection characters).
const HIDDEN_CONTROL_RE = /[\u202A-\u202E\u2066-\u2069]|\uDB40[\uDC00-\uDC7F]/g;
const SINGLE_URL_RE = /^(?:https?|goat-thread):\/\/\S+$/i;

/** Strips a leading UTF-8 BOM and normalizes CRLF, CR, and Unicode line/paragraph separators to LF. */
export function normalizePastedLineEndings(raw: string): string {
  if (raw.length === 0) return "";
  const withoutBom = raw.charCodeAt(0) === 0xfeff ? raw.slice(1) : raw;
  return withoutBom.replace(/\r\n?|\u2028|\u2029/g, "\n");
}

/** Normalizes line endings and removes invisible bidi-override and Unicode tag characters. */
export function sanitizePastedText(raw: string): {
  readonly text: string;
  readonly strippedHiddenChars: number;
} {
  const normalized = normalizePastedLineEndings(raw);
  if (normalized.length === 0) return { text: "", strippedHiddenChars: 0 };
  let strippedHiddenChars = 0;
  const text = normalized.replace(HIDDEN_CONTROL_RE, () => {
    strippedHiddenChars += 1;
    return "";
  });
  return { text, strippedHiddenChars };
}

/**
 * Counts normalized lines in pasted text, ignoring a single trailing newline so copying N full lines
 * with a trailing EOL from an editor reports N lines rather than N+1.
 */
export function countPastedTextLines(text: string): number {
  const normalized = normalizePastedLineEndings(text);
  if (normalized.length === 0) return 0;
  const end =
    normalized.length > 1 && normalized.charCodeAt(normalized.length - 1) === 10
      ? normalized.length - 1
      : normalized.length;
  let lines = 1;
  for (let i = 0; i < end; i += 1) {
    if (normalized.charCodeAt(i) === 10) lines += 1;
  }
  return lines;
}

/** Returns true when trimmed pasted text is a single HTTP(S) or GOAT thread URL with no whitespace. */
export function isSinglePastedUrl(text: string): boolean {
  const trimmed = text.trim();
  if (trimmed.length === 0 || /[\s\r\n]/.test(trimmed)) return false;
  return SINGLE_URL_RE.test(trimmed);
}

/** Conservative O(1) token estimate (~4 UTF-8 bytes per token) for pasted-text chip badges. */
export function estimatePastedTextTokens(byteLength: number): number {
  if (!Number.isFinite(byteLength) || byteLength <= 0) return 0;
  return Math.max(1, Math.ceil(byteLength / 4));
}

/** Formats a byte count into a compact human-readable size label (`B`, `KB`, `MB`). */
export function formatComposerByteSize(bytes: number): string {
  const safe = Number.isFinite(bytes) && bytes > 0 ? Math.floor(bytes) : 0;
  if (safe < 1024) return `${safe} B`;
  const kb = safe / 1024;
  if (kb < 1024) return `${Math.round(kb)} KB`;
  return `${(kb / 1024).toFixed(1)} MB`;
}

/** Extracts the first non-empty line, collapsed to single spaces and bounded cleanly at surrogate boundaries. */
export function extractPastedTextPreview(
  text: string,
  maxChars = COMPOSER_PASTE_PREVIEW_MAX_CHARS,
): string {
  const normalized = normalizePastedLineEndings(text);
  const lines = normalized.split("\n");
  let first = "";
  for (const line of lines) {
    const trimmed = line.trim().replace(/\s+/g, " ");
    if (trimmed.length > 0) {
      first = trimmed;
      break;
    }
  }
  if (first.length <= maxChars) return first;
  const last = first.charCodeAt(maxChars - 1);
  const cut = last >= 0xd800 && last <= 0xdbff ? maxChars - 1 : maxChars;
  return `${first.slice(0, Math.max(1, cut)).trimEnd()}…`;
}

export function wouldComposerPasteExceedLimit(input: {
  readonly valueLength: number;
  readonly selection?: { readonly start: number; readonly end: number } | undefined;
  readonly textLength: number;
  readonly maxLength?: number | undefined;
}): boolean {
  const maxLength = input.maxLength ?? COMPOSER_PASTE_MAX_INPUT_CHARS;
  const start = input.selection ? Math.max(0, Math.min(input.valueLength, input.selection.start)) : input.valueLength;
  const end = input.selection ? Math.max(start, Math.min(input.valueLength, input.selection.end)) : input.valueLength;
  return input.valueLength - (end - start) + input.textLength > maxLength;
}

export function replaceComposerTextSelection(input: {
  readonly value: string;
  readonly selection: { readonly start: number; readonly end: number };
  readonly text: string;
}): { readonly value: string; readonly cursor: number } {
  const start = Math.max(0, Math.min(input.value.length, input.selection.start));
  const end = Math.max(start, Math.min(input.value.length, input.selection.end));
  return {
    value: `${input.value.slice(0, start)}${input.text}${input.value.slice(end)}`,
    cursor: start + input.text.length,
  };
}

/**
 * Classifies pasted text into `.txt` attachment chip vs inline insertion using unified Web + Mobile thresholds
 * and smart bypasses (manual Shift+Mod+V bypass, single URL, inside code block, and 120K wire-limit override).
 */
export function classifyComposerPaste(input: {
  readonly text: string;
  readonly canAttach: boolean;
  readonly bypass?: boolean | undefined;
  readonly inCodeBlock?: boolean | undefined;
  readonly wouldExceedInputLimit?: boolean | undefined;
  readonly currentDraftChars?: number | undefined;
  readonly selectionChars?: number | undefined;
  readonly maxInputChars?: number | undefined;
  readonly minBytes?: number | undefined;
  readonly minLines?: number | undefined;
}): ComposerPasteClassification {
  const { text: sanitizedText, strippedHiddenChars } = sanitizePastedText(input.text);
  if (sanitizedText.length === 0) {
    return {
      disposition: "inline",
      reason: "empty",
      sanitizedText,
      strippedHiddenChars,
      byteLength: 0,
      charCount: 0,
      lineCount: 0,
      exceedsInputLimit: false,
    };
  }

  const byteLength = utf8Length(sanitizedText);
  const charCount = sanitizedText.length;
  const lineCount = countPastedTextLines(sanitizedText);
  const maxInputChars = input.maxInputChars ?? COMPOSER_PASTE_MAX_INPUT_CHARS;
  const minBytes = input.minBytes ?? COMPOSER_PASTE_COLLAPSE_MIN_BYTES;
  const minLines = input.minLines ?? COMPOSER_PASTE_COLLAPSE_MIN_LINES;

  const computedExceeds =
    typeof input.currentDraftChars === "number"
      ? input.currentDraftChars - Math.max(0, input.selectionChars ?? 0) + charCount > maxInputChars
      : false;
  const exceedsInputLimit = input.wouldExceedInputLimit === true || computedExceeds;

  if (input.bypass) {
    return {
      disposition: "inline",
      reason: "manual_bypass",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit,
    };
  }

  // Wire-limit overflow overrides below-threshold, single-URL, and code-block bypasses.
  if (exceedsInputLimit) {
    return {
      disposition: input.canAttach ? "attachment" : "inline",
      reason: input.canAttach ? "input_limit" : "input_limit_unavailable",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: true,
    };
  }

  if (!input.canAttach) {
    return {
      disposition: "inline",
      reason: "attachments_unavailable",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: false,
    };
  }

  if (isSinglePastedUrl(sanitizedText)) {
    return {
      disposition: "inline",
      reason: "single_url",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: false,
    };
  }

  if (input.inCodeBlock) {
    return {
      disposition: "inline",
      reason: "inside_code_block",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: false,
    };
  }

  if (charCount >= minBytes || byteLength >= minBytes) {
    return {
      disposition: "attachment",
      reason: "byte_threshold",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: false,
    };
  }

  if (lineCount >= minLines) {
    return {
      disposition: "attachment",
      reason: "line_threshold",
      sanitizedText,
      strippedHiddenChars,
      byteLength,
      charCount,
      lineCount,
      exceedsInputLimit: false,
    };
  }

  return {
    disposition: "inline",
    reason: "below_threshold",
    sanitizedText,
    strippedHiddenChars,
    byteLength,
    charCount,
    lineCount,
    exceedsInputLimit: false,
  };
}

/** Returns the next unused sequential `.txt` filename (`pasted-text.txt`, `pasted-text-2.txt`, …). */
export function nextPastedTextFileName(existingNames: ReadonlyArray<string>): string {
  const names = new Set(existingNames.map((name) => name.toLowerCase()));
  if (!names.has("pasted-text.txt")) return "pasted-text.txt";
  for (let sequence = 2; ; sequence += 1) {
    const candidate = `pasted-text-${sequence}.txt`;
    if (!names.has(candidate)) return candidate;
  }
}

/** True when a pasted text block is small enough to safely unwrap inline into the composer editor. */
export function canUnwrapPastedTextInline(
  textOrCharCount: string | number,
  currentDraftChars = 0,
  maxInputChars = COMPOSER_PASTE_MAX_INPUT_CHARS,
  maxUnwrapChars = COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
): boolean {
  const chars = typeof textOrCharCount === "string" ? textOrCharCount.length : textOrCharCount;
  // Reserve 2 chars for the "\n\n" separator when appending to non-empty draft text.
  const separatorOverhead = currentDraftChars > 0 ? 2 : 0;
  return chars <= maxUnwrapChars && currentDraftChars + separatorOverhead + chars <= maxInputChars;
}

/** Builds deterministic `.txt` chip metadata shared by Web and Mobile. */
export function buildPastedTextChipMeta(
  text: string,
  existingNames: ReadonlyArray<string> = [],
): PastedTextChipMeta {
  const byteLength = utf8Length(text);
  const charCount = text.length;
  const lineCount = countPastedTextLines(text);
  const fileName = nextPastedTextFileName(existingNames);
  const preview = extractPastedTextPreview(text);
  return {
    fileName,
    byteLength,
    charCount,
    lineCount,
    preview: preview.length > 0 ? preview : fileName,
    estimatedTokens: estimatePastedTextTokens(byteLength),
    contentHash: cyrb53(text),
    canInlineUnwrap: canUnwrapPastedTextInline(charCount),
  };
}

/**
 * 1-click reverse-state helper: restores a collapsed `.txt` chip back into composer text while enforcing
 * editor responsiveness (`<= 25K` chars) and wire input limits (`<= 120K` chars).
 */
export function unwrapPastedTextInline(input: {
  readonly currentText: string;
  readonly pasteText: string;
  readonly selection?: { readonly start: number; readonly end: number } | undefined;
  readonly maxUnwrapChars?: number | undefined;
  readonly maxInputChars?: number | undefined;
}): UnwrapPastedTextResult {
  const maxUnwrapChars = input.maxUnwrapChars ?? COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS;
  const maxInputChars = input.maxInputChars ?? COMPOSER_PASTE_MAX_INPUT_CHARS;
  if (input.pasteText.length > maxUnwrapChars) {
    return { ok: false, reason: "too_large_for_inline" };
  }
  if (input.selection) {
    const replaced = replaceComposerTextSelection({
      value: input.currentText,
      selection: input.selection,
      text: input.pasteText,
    });
    if (replaced.value.length > maxInputChars) {
      return { ok: false, reason: "exceeds_input_limit" };
    }
    return { ok: true, text: replaced.value, cursor: replaced.cursor };
  }
  const nextText =
    input.currentText.length === 0
      ? input.pasteText
      : input.currentText.endsWith("\n")
        ? `${input.currentText}${input.pasteText}`
        : `${input.currentText}\n\n${input.pasteText}`;
  if (nextText.length > maxInputChars) {
    return { ok: false, reason: "exceeds_input_limit" };
  }
  return { ok: true, text: nextText, cursor: nextText.length };
}
