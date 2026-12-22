// What makes a paste into a terminal risky, and the paste without it (pure). The terminal asks before it sends a risky
// paste; a clean one goes through at once.
import { stripAnsi } from "./terminalOsc.ts";
import { utf8ByteLength } from "./utf8.ts";

export type PasteHazardKind =
  | "nul_byte"
  | "bracketed_paste_escape"
  | "dangerous_control"
  | "multiline_unbracketed"
  | "large_payload";

/** A piece of the preview: text of the paste, or the mark that stands for a control character or line break. */
export interface PastePreviewPart {
  readonly text: string;
  readonly control: boolean;
}

export interface PasteHazardReport {
  readonly hazardous: boolean;
  readonly hazards: readonly PasteHazardKind[];
  readonly byteLength: number;
  readonly lineCount: number;
  /** The start of the text, with every control character and line break as a visible mark. */
  readonly preview: readonly PastePreviewPart[];
  /** The preview leaves something out. */
  readonly previewTruncated: boolean;
  /** Without its control characters the paste is safe to send (its size may still be large). */
  readonly canSanitize: boolean;
}

export const LARGE_PASTE_BYTES = 16_384;
export const PASTE_PREVIEW_MAX_CHARS = 512;
export const PASTE_PREVIEW_MAX_LINES = 12;

// The marks that end or start a bracketed paste: text that carries one can leave the paste and type on its own.
const PASTE_MARKS = /(?:\x1b\[|\x9b)20[01]~/;
const ALL_PASTE_MARKS = /(?:\x1b\[|\x9b)20[01]~/g;
// Control characters except tab, line feed and carriage return; NUL is reported on its own.
const CONTROLS = /[\x01-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/;
const ALL_CONTROLS = /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g;
const LINE_BREAK = /\r\n|\r|\n/;

/** The paste without paste marks, escape sequences and control characters. Tabs and line breaks stay. */
export function sanitizeTerminalPaste(text: string): string {
  // Removing one mark can join the halves of another, so repeat until none is left.
  let plain = text;
  while (PASTE_MARKS.test(plain)) plain = plain.replace(ALL_PASTE_MARKS, "");
  return stripAnsi(plain).replace(ALL_CONTROLS, "");
}

function hazardsOf(text: string, bracketedPasteEnabled: boolean, byteLength: number): PasteHazardKind[] {
  const hazards: PasteHazardKind[] = [];
  if (text.includes("\0")) hazards.push("nul_byte");
  if (PASTE_MARKS.test(text)) hazards.push("bracketed_paste_escape");
  if (CONTROLS.test(text)) hazards.push("dangerous_control");
  if (!bracketedPasteEnabled && LINE_BREAK.test(text)) hazards.push("multiline_unbracketed");
  if (byteLength >= LARGE_PASTE_BYTES) hazards.push("large_payload");
  return hazards;
}

const MARKS = /(?:\x1b\[|\x9b)20[01]~|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g;

function visible(mark: string): string {
  if (mark.length > 1) return "<ESC[" + mark.slice(-4) + ">";
  const code = mark.charCodeAt(0);
  if (code < 0x20) return String.fromCharCode(0x2400 + code);
  if (code === 0x7f) return "\u2421";
  return "<0x" + code.toString(16).toUpperCase() + ">";
}

function previewOf(text: string): { preview: PastePreviewPart[]; previewTruncated: boolean } {
  let head = text.slice(0, PASTE_PREVIEW_MAX_CHARS);
  // Never show half of an emoji.
  if (/[\ud800-\udbff]$/.test(head)) head = head.slice(0, -1);
  const lines = head.split(LINE_BREAK);
  const shown = lines.slice(0, PASTE_PREVIEW_MAX_LINES);
  const preview: PastePreviewPart[] = [];
  const add = (part: string, control: boolean) => {
    if (part !== "") preview.push({ text: part, control });
  };
  shown.forEach((line, index) => {
    if (index > 0) {
      add("\u21b5", true);
      add("\n", false);
    }
    let from = 0;
    for (const mark of line.matchAll(MARKS)) {
      add(line.slice(from, mark.index), false);
      add(visible(mark[0]), true);
      from = mark.index + mark[0].length;
    }
    add(line.slice(from), false);
  });
  return { preview, previewTruncated: head.length < text.length || shown.length < lines.length };
}

export function classifyTerminalPaste(text: string, bracketedPasteEnabled: boolean): PasteHazardReport {
  const byteLength = utf8ByteLength(text);
  const hazards = hazardsOf(text, bracketedPasteEnabled, byteLength);
  const report = { hazardous: hazards.length > 0, hazards, byteLength };
  if (!report.hazardous) return { ...report, lineCount: 1, preview: [], previewTruncated: false, canSanitize: false };
  const controls = hazards.some((kind) => kind === "nul_byte" || kind === "bracketed_paste_escape" || kind === "dangerous_control");
  const plain = controls ? sanitizeTerminalPaste(text) : "";
  const left = hazardsOf(plain, bracketedPasteEnabled, 0);
  return {
    ...report,
    lineCount: text.split(LINE_BREAK).length,
    ...previewOf(text),
    canSanitize: controls && plain.trim().length > 0 && left.length === 0,
  };
}
