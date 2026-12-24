// What the question before a risky terminal paste shows of the text (pure). Apart from terminalPasteHazard.ts, so only
// the dialog loads it.

/** A piece of the preview: text of the paste, or the mark that stands for a control character or line break. */
export interface PastePreviewPart {
  readonly text: string;
  readonly control: boolean;
}

export interface PastePreview {
  readonly parts: readonly PastePreviewPart[];
  /** The preview leaves something out. */
  readonly truncated: boolean;
}

const MAX_CHARS = 512;
const MAX_LINES = 12;
const LINE_BREAK = /\r\n|\r|\n/;
const MARKS = /(?:\x1b\[|\x9b)20[01]~|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g;

function visible(mark: string): string {
  if (mark.length > 1) return "<ESC[" + mark.slice(-4) + ">";
  const code = mark.charCodeAt(0);
  if (code < 0x20) return String.fromCharCode(0x2400 + code);
  if (code === 0x7f) return "\u2421";
  return "<0x" + code.toString(16).toUpperCase() + ">";
}

/** The start of a paste, with every control character and line break as a visible mark. */
export function terminalPastePreview(text: string): PastePreview {
  let head = text.slice(0, MAX_CHARS);
  // Never show half of an emoji.
  if (/[\ud800-\udbff]$/.test(head)) head = head.slice(0, -1);
  const lines = head.split(LINE_BREAK);
  const shown = lines.slice(0, MAX_LINES);
  const parts: PastePreviewPart[] = [];
  const add = (part: string, control: boolean) => {
    if (part !== "") parts.push({ text: part, control });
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
  return { parts, truncated: head.length < text.length || shown.length < lines.length };
}
