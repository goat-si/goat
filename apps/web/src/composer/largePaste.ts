import {
  buildPastedTextChipMeta,
  canUnwrapPastedTextInline,
  classifyComposerPaste,
  COMPOSER_PASTE_MAX_INPUT_CHARS,
  countPastedTextLines,
  formatComposerByteSize,
  unwrapPastedTextInline,
  utf8Length,
  type ComposerPasteClassification,
  type PastedTextChipMeta,
  type UnwrapPastedTextResult,
} from "@goat2/client";
import { getWebLocale, webT, type useWebT, type WebLocale } from "../i18n/index.ts";

// Unified long-paste auto-collapse (>= 5 KiB UTF-8 or >= 25 lines) and Cmd/Ctrl+Shift+V paste-as-plain-text helpers.
// Core thresholds, metadata, smart bypasses, and reverse-state unwrap live in @goat2/client so Web and Mobile stay in parity.

export const DESKTOP_PASTE_AS_TEXT_EVENT = "goat:paste-as-text";
export const PASTE_AS_TEXT_ARM_WINDOW_MS = 1500;

export interface LargePasteChip {
  readonly id: string;
  readonly text: string;
  readonly byteLength: number;
  readonly lineCount: number;
  readonly createdAt: string;
  readonly label: string;
  readonly fileName: string;
  readonly preview: string;
  readonly estimatedTokens: number;
  readonly contentHash: string;
  readonly canInlineUnwrap: boolean;
}

export function utf8ByteLength(text: string): number {
  return utf8Length(text);
}

export function countLines(text: string): number {
  return countPastedTextLines(text);
}

export function formatPasteByteSize(bytes: number): string {
  return formatComposerByteSize(bytes);
}

export function formatLargePasteLabel(byteLength: number, lineCount: number, t: ReturnType<typeof useWebT> = webT): string {
  const size = formatPasteByteSize(byteLength);
  return t(lineCount === 1 ? "composer.pastedTextOne" : "composer.pastedTextOther", { size, count: lineCount });
}

/**
 * Evaluates a pasted plain-text payload using the shared @goat2/client policy (5 KiB UTF-8 / 25 lines / 120K cap,
 * smart bypass for manual Shift+Mod+V, single URLs, code blocks, and hidden Unicode character stripping).
 */
export function evaluateLargePaste(input: {
  readonly text: string;
  readonly canAttach?: boolean | undefined;
  readonly bypass?: boolean | undefined;
  readonly inCodeBlock?: boolean | undefined;
  readonly wouldExceedInputLimit?: boolean | undefined;
  readonly currentDraftChars?: number | undefined;
  readonly selectionChars?: number | undefined;
}): ComposerPasteClassification {
  return classifyComposerPaste({
    text: input.text,
    canAttach: input.canAttach ?? true,
    bypass: input.bypass,
    inCodeBlock: input.inCodeBlock,
    wouldExceedInputLimit: input.wouldExceedInputLimit,
    currentDraftChars: input.currentDraftChars,
    selectionChars: input.selectionChars,
  });
}

let pasteSeq = 0;
function nextPasteId(): string {
  pasteSeq += 1;
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `paste-${crypto.randomUUID()}`;
  }
  return `paste-${Date.now()}-${pasteSeq}`;
}

export function createLargePasteChip(
  text: string,
  options?: {
    readonly id?: string | undefined;
    readonly now?: (() => Date) | undefined;
    readonly existingNames?: ReadonlyArray<string> | undefined;
  },
): LargePasteChip {
  const meta = buildPastedTextChipMeta(text, options?.existingNames);
  return {
    id: options?.id ?? nextPasteId(),
    text,
    byteLength: meta.byteLength,
    lineCount: meta.lineCount,
    createdAt: (options?.now ? options.now() : new Date()).toISOString(),
    label: formatLargePasteLabel(meta.byteLength, meta.lineCount),
    fileName: meta.fileName,
    preview: meta.preview,
    estimatedTokens: meta.estimatedTokens,
    contentHash: meta.contentHash,
    canInlineUnwrap: meta.canInlineUnwrap,
  };
}

/**
 * Hydrates a stored/legacy paste object into a complete LargePasteChip with deterministic metadata.
 */
export function hydrateLargePasteChip(raw: {
  readonly id: string;
  readonly text: string;
  readonly byteLength?: number | undefined;
  readonly lineCount?: number | undefined;
  readonly createdAt?: string | undefined;
  readonly label?: string | undefined;
  readonly fileName?: string | undefined;
  readonly preview?: string | undefined;
  readonly estimatedTokens?: number | undefined;
  readonly contentHash?: string | undefined;
  readonly canInlineUnwrap?: boolean | undefined;
}): LargePasteChip {
  const meta = buildPastedTextChipMeta(raw.text);
  const byteLength =
    typeof raw.byteLength === "number" && Number.isFinite(raw.byteLength) && raw.byteLength > 0
      ? Math.floor(raw.byteLength)
      : meta.byteLength;
  const lineCount =
    typeof raw.lineCount === "number" && Number.isFinite(raw.lineCount) && raw.lineCount > 0
      ? Math.floor(raw.lineCount)
      : meta.lineCount;
  const createdAt =
    typeof raw.createdAt === "string" && raw.createdAt.length > 0
      ? raw.createdAt
      : new Date(0).toISOString();
  const fileName =
    typeof raw.fileName === "string" && raw.fileName.length > 0 ? raw.fileName : meta.fileName;
  const preview =
    typeof raw.preview === "string" && raw.preview.length > 0 ? raw.preview : meta.preview;
  const label =
    typeof raw.label === "string" && raw.label.length > 0
      ? raw.label
      : formatLargePasteLabel(byteLength, lineCount);
  const estimatedTokens =
    typeof raw.estimatedTokens === "number" &&
    Number.isFinite(raw.estimatedTokens) &&
    raw.estimatedTokens > 0
      ? Math.floor(raw.estimatedTokens)
      : meta.estimatedTokens;
  const contentHash =
    typeof raw.contentHash === "string" && raw.contentHash.length > 0
      ? raw.contentHash
      : meta.contentHash;
  const canInlineUnwrap =
    typeof raw.canInlineUnwrap === "boolean"
      ? raw.canInlineUnwrap
      : canUnwrapPastedTextInline(raw.text);
  return {
    id: raw.id,
    text: raw.text,
    byteLength,
    lineCount,
    createdAt,
    label,
    fileName,
    preview,
    estimatedTokens,
    contentHash,
    canInlineUnwrap,
  };
}

/**
 * Expands any collapsed large-paste pills that are NOT backed by a live ready `.txt` attachment upload
 * back into the submitted prompt payload in exact insertion order.
 */
export function expandComposerPayload(
  text: string,
  largePastes: ReadonlyArray<LargePasteChip>,
  uploadedPasteChipIds?: ReadonlySet<string>,
): string {
  const inlinePastes =
    uploadedPasteChipIds && uploadedPasteChipIds.size > 0
      ? largePastes.filter((chip) => !uploadedPasteChipIds.has(chip.id))
      : largePastes;
  if (inlinePastes.length === 0) return text;
  const trimmed = text.trim();
  const pasteBodies = inlinePastes.map((chip) => chip.text);
  if (trimmed.length === 0) {
    return pasteBodies.join("\n\n");
  }
  return [text.trimEnd(), ...pasteBodies].join("\n\n");
}

/** True when a chip's body alone fits in one message (the host's 120,000-char limit), so it can be sent inline. */
export function canSendPastedTextInline(chip: Pick<LargePasteChip, "text">): boolean {
  return chip.text.length <= COMPOSER_PASTE_MAX_INPUT_CHARS;
}

/**
 * True when this send expands at least one chip inline (no live ready upload in the send) and the payload passes the
 * host's message limit: the send must stop with a reason instead of reaching the host, which would refuse it.
 */
export function sendsPastedTextInlineOverLimit(
  payload: string,
  largePastes: ReadonlyArray<Pick<LargePasteChip, "id">>,
  uploadedPasteChipIds?: ReadonlySet<string>,
): boolean {
  return (
    payload.length > COMPOSER_PASTE_MAX_INPUT_CHARS &&
    largePastes.some((chip) => uploadedPasteChipIds?.has(chip.id) !== true)
  );
}

/** Why a send stops (sendsPastedTextInlineOverLimit), or null when it may go. */
export function pastedTextInlineSendRefusal(
  payload: string,
  largePastes: ReadonlyArray<Pick<LargePasteChip, "id">>,
  uploadedPasteChipIds: ReadonlySet<string> | undefined,
  locale?: WebLocale,
): string | null {
  if (!sendsPastedTextInlineOverLimit(payload, largePastes, uploadedPasteChipIds)) return null;
  const max = COMPOSER_PASTE_MAX_INPUT_CHARS.toLocaleString(locale ?? getWebLocale());
  return webT("composer.pastedTextInlineTooLong", { max }, locale);
}

/** Content-addressed id of a chip revision made by an edit in the pasted-text viewer. */
export function pastedTextRevisionId(contentHash: string): string {
  return `paste-rev-${contentHash}`;
}

/**
 * The chip for an edited body: content-addressed id, the previous chip's file name, and metadata the viewer's worker
 * computed (buildPastedTextChipMeta), so a 5 MB body is never measured on the composer's thread.
 */
export function revisePastedTextChip(
  previous: Pick<LargePasteChip, "fileName">,
  text: string,
  meta: PastedTextChipMeta,
  now: () => Date = () => new Date(),
): LargePasteChip {
  return {
    id: pastedTextRevisionId(meta.contentHash),
    text,
    byteLength: meta.byteLength,
    lineCount: meta.lineCount,
    createdAt: now().toISOString(),
    label: formatLargePasteLabel(meta.byteLength, meta.lineCount),
    fileName: previous.fileName,
    preview: meta.preview === meta.fileName ? previous.fileName : meta.preview,
    estimatedTokens: meta.estimatedTokens,
    contentHash: meta.contentHash,
    canInlineUnwrap: meta.canInlineUnwrap,
  };
}

/** Size-gated 1-click reverse state: unwraps a chip back into draft text via shared @goat2/client logic. */
export function unwrapLargePasteIntoText(
  currentText: string,
  chip: Pick<LargePasteChip, "text">,
): UnwrapPastedTextResult {
  return unwrapPastedTextInline({
    currentText,
    pasteText: chip.text,
  });
}

/** Non-Latin layouts (Cyrillic, Greek, Korean) report the typed letter; fall back to physical code. */
function isVKey(event: { readonly key: string; readonly code?: string }): boolean {
  const key = event.key.toLowerCase();
  return /^[a-z]$/.test(key) ? key === "v" : event.code === "KeyV";
}

/** Matches Cmd+Shift+V on macOS and Ctrl+Shift+V on Windows/Linux (v1 textPaste.ts:13-25). */
export function isPasteAsPlainTextShortcut(
  event: Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"> & {
    readonly code?: string;
  },
  macPlatform: boolean,
): boolean {
  return (
    isVKey(event) &&
    event.shiftKey &&
    !event.altKey &&
    (macPlatform ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey)
  );
}

export interface PasteAsTextArm {
  arm(now?: number): void;
  consume(now?: number): boolean;
  isArmed(now?: number): boolean;
  clear(): void;
}

export function createPasteAsTextArm(windowMs = PASTE_AS_TEXT_ARM_WINDOW_MS): PasteAsTextArm {
  let until = 0;
  return {
    arm(now = Date.now()) {
      until = now + windowMs;
    },
    isArmed(now = Date.now()) {
      return until > 0 && now <= until;
    },
    consume(now = Date.now()) {
      const armed = until > 0 && now <= until;
      until = 0;
      return armed;
    },
    clear() {
      until = 0;
    },
  };
}
