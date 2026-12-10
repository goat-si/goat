// A terminal's text as a composer insert (MUX-3 §4.2): the capped, ANSI-free block of @goat2/client
// buildTerminalContextChip under a one-line header, fenced so backticks in the output cannot close it. Pure.
import { buildTerminalContextChip, type TerminalChipSource, type TerminalContextChip } from "@goat2/client";

function fenceFor(text: string): string {
  let longest = 2;
  for (const match of text.matchAll(/`+/g)) longest = Math.max(longest, match[0].length);
  return "`".repeat(longest + 1);
}

export interface TerminalChatInsert {
  readonly text: string;
  readonly chip: TerminalContextChip;
}

/** The block to insert, or null when nothing printable is left. */
export function terminalChatInsert(raw: string, options: {
  readonly source: TerminalChipSource;
  readonly targetMachineName: string;
  readonly header: (source: string) => string;
  readonly omissionLine: (count: number) => string;
}): TerminalChatInsert | null {
  const chip = buildTerminalContextChip(raw, { source: options.source, targetMachineName: options.targetMachineName, omissionLine: options.omissionLine });
  if (chip.text.trim().length === 0) return null;
  const fence = fenceFor(chip.text);
  return { chip, text: options.header(chip.header) + "\n" + fence + "\n" + chip.text + "\n" + fence + "\n" };
}
