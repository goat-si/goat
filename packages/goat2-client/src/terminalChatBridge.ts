// Chat x Terminal (Part 7 MUX-3 §4.2-§4.3): a terminal selection becomes a capped, ANSI-free context block for a chat
// composer, and a chat code block reaches a terminal as one bracketed paste that never runs by itself. Pure.
import { stripAnsi } from "./terminalOsc.ts";

export const TERMINAL_CHIP_MAX_BYTES = 8 * 1024;
export const TERMINAL_CHIP_MAX_LINES = 200;

/** UTF-8 length of a string (zero-allocation charCodeAt loop matching TextEncoder, no DOM required). */
export function utf8Length(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const trail = text.charCodeAt(i + 1);
      if (trail >= 0xdc00 && trail <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        // Lone high surrogate encodes as U+FFFD (3 bytes) in UTF-8.
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

function cutToBytes(text: string, maxBytes: number, fromEnd: boolean): string {
  const chars = Array.from(text);
  let bytes = 0;
  const kept: string[] = [];
  for (let i = 0; i < chars.length; i += 1) {
    const char = chars[fromEnd ? chars.length - 1 - i : i] as string;
    const size = utf8Length(char);
    if (bytes + size > maxBytes) break;
    bytes += size;
    kept.push(char);
  }
  return (fromEnd ? kept.reverse() : kept).join("");
}

function plainLines(raw: string): string[] {
  const lines = stripAnsi(raw).split("\n").map((line) => line.replace(/\s+$/, ""));
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  while (lines.length > 0 && lines[0] === "") lines.shift();
  return lines;
}

export interface TerminalChipSource {
  readonly label: string;
  readonly machineName: string;
  readonly cwd: string | null;
}

export interface TerminalContextChip {
  readonly text: string;
  readonly header: string;
  readonly lines: number;
  readonly omittedLines: number;
  readonly truncated: boolean;
  readonly crossMachine: boolean;
}

/**
 * Caps a selection at 200 lines and 8 KiB, keeping the head and the tail around one omission line. Across machines
 * the header names only the terminal and its machine: no path of the other machine is relayed.
 */
export function buildTerminalContextChip(raw: string, options: {
  readonly source: TerminalChipSource;
  readonly targetMachineName: string;
  readonly omissionLine: (omittedLines: number) => string;
  readonly maxLines?: number;
  readonly maxBytes?: number;
}): TerminalContextChip {
  const maxLines = options.maxLines ?? TERMINAL_CHIP_MAX_LINES;
  const maxBytes = options.maxBytes ?? TERMINAL_CHIP_MAX_BYTES;
  const all = plainLines(raw);
  const crossMachine = options.source.machineName !== options.targetMachineName;
  const header = crossMachine
    ? options.source.label + " @ " + options.source.machineName
    : options.source.cwd ? options.source.label + " (" + options.source.cwd + ")" : options.source.label;
  const whole = all.join("\n");
  if (all.length <= maxLines && utf8Length(whole) <= maxBytes) {
    return { text: whole, header, lines: all.length, omittedLines: 0, truncated: false, crossMachine };
  }
  // Reserve room for the omission line, then split the rest between head and tail by lines, then by bytes.
  const marker = options.omissionLine(all.length);
  const budgetLines = Math.max(2, maxLines - 1);
  const headCount = Math.ceil(budgetLines / 2);
  const tailCount = Math.min(budgetLines - headCount, Math.max(0, all.length - headCount));
  const budgetBytes = Math.max(0, maxBytes - utf8Length(marker) - 2);
  const half = Math.floor(budgetBytes / 2);
  const take = (lines: string[], fromEnd: boolean): string[] => {
    const out: string[] = [];
    let bytes = 0;
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[fromEnd ? lines.length - 1 - i : i] as string;
      const size = utf8Length(line) + 1;
      if (bytes + size > half) {
        if (out.length === 0) out.push(cutToBytes(line, Math.max(0, half - 1), fromEnd));
        break;
      }
      bytes += size;
      out.push(line);
    }
    return fromEnd ? out.reverse() : out;
  };
  const head = take(all.slice(0, headCount), false);
  const tail = take(all.slice(all.length - tailCount), true);
  const omittedLines = all.length - head.length - tail.length;
  const text = [...head, options.omissionLine(omittedLines), ...tail].join("\n");
  return { text, header, lines: head.length + tail.length, omittedLines, truncated: true, crossMachine };
}

/** The last n printed lines of raw output (ANSI-free, trailing blank lines dropped): "Attach last 50 lines". */
export function lastTerminalLines(raw: string, count: number): string {
  const lines = plainLines(raw);
  return lines.slice(Math.max(0, lines.length - count)).join("\n");
}

const PASTE_START = "\x1b[200~";
const PASTE_END = "\x1b[201~";

/**
 * Text for one bracketed paste: CRLF and CR become LF, escapes and other controls (an embedded end marker included)
 * are removed so the text cannot leave the paste, and trailing newlines go so nothing runs until the person presses
 * Enter. Empty for blank text.
 */
export function bracketedPaste(text: string): string {
  const body = stripAnsi(text.replace(/\x1b\[20[01]~/g, "").replace(/\r\n?/g, "\n")).replace(/\n+$/, "");
  return body.trim().length === 0 ? "" : PASTE_START + body + PASTE_END;
}

export type TerminalPaste =
  | { readonly ok: true; readonly data: string }
  | { readonly ok: false; readonly reason: "empty" | "multiline_unbracketed" };

/**
 * What a chat code block sends to a terminal, given whether the program enabled bracketed paste (DEC mode 2004). With
 * it on: one bracketed paste. With it off, a newline would run each line as it arrives, so only a single line goes
 * (bare, no CR) and several lines are refused.
 */
export function terminalPasteData(text: string, bracketedMode: boolean): TerminalPaste {
  const pasted = bracketedPaste(text);
  if (pasted === "") return { ok: false, reason: "empty" };
  if (bracketedMode) return { ok: true, data: pasted };
  const body = pasted.slice(PASTE_START.length, -PASTE_END.length);
  return body.includes("\n") ? { ok: false, reason: "multiline_unbracketed" } : { ok: true, data: body };
}
