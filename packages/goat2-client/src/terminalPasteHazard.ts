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

export interface PasteHazardReport {
  readonly hazardous: boolean;
  readonly hazards: readonly PasteHazardKind[];
  readonly byteLength: number;
  readonly lineCount: number;
  readonly text: string;
  /** Without its control characters the paste is safe to send (its size may still be large). */
  readonly canSanitize: boolean;
}

export const LARGE_PASTE_BYTES = 16_384;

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

export function classifyTerminalPaste(text: string, bracketedPasteEnabled: boolean): PasteHazardReport {
  const byteLength = utf8ByteLength(text);
  const hazards = hazardsOf(text, bracketedPasteEnabled, byteLength);
  const report = { hazardous: hazards.length > 0, hazards, byteLength, text };
  if (!report.hazardous) return { ...report, lineCount: 1, canSanitize: false };
  const controls = hazards.some((kind) => kind === "nul_byte" || kind === "bracketed_paste_escape" || kind === "dangerous_control");
  const plain = controls ? sanitizeTerminalPaste(text) : "";
  const left = hazardsOf(plain, bracketedPasteEnabled, 0);
  return {
    ...report,
    lineCount: text.split(LINE_BREAK).length,
    canSanitize: controls && plain.trim().length > 0 && left.length === 0,
  };
}
