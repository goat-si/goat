import { webT } from "../../../../i18n/index.ts";
// Large-paste auto-collapse (>= 32KB UTF-8) and Cmd/Ctrl+Shift+V paste-as-plain-text helpers.
// Adapted from GOAT v1 packages/client-runtime/src/textPaste.ts and apps/web/src/lib/desktopPasteAsText.ts
// (@916b5ccc1b2, MIT; docs/PROVENANCE.md).

export const LARGE_PASTE_THRESHOLD_BYTES = 32 * 1024;
export const DESKTOP_PASTE_AS_TEXT_EVENT = "goat:paste-as-text";
export const PASTE_AS_TEXT_ARM_WINDOW_MS = 1500;

export interface LargePasteChip {
  readonly id: string;
  readonly text: string;
  readonly byteLength: number;
  readonly lineCount: number;
  readonly createdAt: string;
  readonly label: string;
}

const textEncoder = new TextEncoder();

export function utf8ByteLength(text: string): number {
  return textEncoder.encode(text).byteLength;
}

export function countLines(text: string): number {
  if (text.length === 0) return 0;
  let lines = 1;
  for (let i = 0; i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) lines += 1;
  }
  return lines;
}

export function formatPasteByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${Math.round(kb)} KB`;
  return `${(kb / 1024).toFixed(1)} MB`;
}

export function formatLargePasteLabel(byteLength: number, lineCount: number): string {
  const size = formatPasteByteSize(byteLength);
  return webT(lineCount === 1 ? "composer.pastedTextOne" : "composer.pastedTextOther", { size, count: lineCount });
}

/**
 * Decides whether a pasted plain-text payload should auto-collapse into a compact pill
 * instead of being dumped directly into the editor DOM (v1 textPaste.ts:34-48).
 */
export function shouldCollapseLargePaste(
  text: string,
  options?: { readonly bypass?: boolean },
): boolean {
  if (options?.bypass || text.length === 0) return false;
  return (
    text.length >= LARGE_PASTE_THRESHOLD_BYTES ||
    utf8ByteLength(text) >= LARGE_PASTE_THRESHOLD_BYTES
  );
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
  options?: { readonly id?: string; readonly now?: () => Date },
): LargePasteChip {
  const byteLength = utf8ByteLength(text);
  const lineCount = countLines(text);
  return {
    id: options?.id ?? nextPasteId(),
    text,
    byteLength,
    lineCount,
    createdAt: (options?.now ? options.now() : new Date()).toISOString(),
    label: formatLargePasteLabel(byteLength, lineCount),
  };
}

/**
 * Expands any collapsed large-paste pills back into the submitted prompt payload in exact
 * insertion order. Returns the plain text unchanged when no collapsed pastes are present.
 */
export function expandComposerPayload(
  text: string,
  largePastes: ReadonlyArray<LargePasteChip>,
): string {
  if (largePastes.length === 0) return text;
  const trimmed = text.trim();
  const pasteBodies = largePastes.map((chip) => chip.text);
  if (trimmed.length === 0) {
    return pasteBodies.join("\n\n");
  }
  return [text.trimEnd(), ...pasteBodies].join("\n\n");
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
