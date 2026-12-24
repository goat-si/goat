const OPENER = ":mark[";

// Inside a list a fence is indented with its item. Backticks later on the line make it a code span.
const FENCE = /^\s*(`{3,}(?![^`]*`)|~{3,})/;
const LIST_ITEM = /^\s*(?:[-*+]|\d{1,9}[.)])\s/;

/** The lines of code blocks: fenced ones, and indented ones outside a list. */
function codeLines(lines: readonly string[]): readonly boolean[] {
  let fence = "";
  let inList = false;
  let afterBlank = true;
  let indented = false;
  return lines.map((line) => {
    const marker = FENCE.exec(line)?.[1] ?? "";
    if (fence) {
      if (marker.startsWith(fence) && line.trim() === marker) fence = "";
      return true;
    }
    if (marker) {
      fence = marker;
      return true;
    }
    if (line.trim() === "") {
      afterBlank = true;
      return indented;
    }
    if (LIST_ITEM.test(line) && !indented) inList = true;
    else if (!/^\s/.test(line)) inList = false;
    indented = !inList && (indented || afterBlank) && /^(?: {4}|\t)/.test(line);
    afterBlank = false;
    return indented;
  });
}

/**
 * An answer without its mark syntax (`:mark[text]{rank=1}` becomes `text`), for previews, excerpts and exports that never
 * parse Markdown and may be cut anywhere. Code keeps its text. Rendered Markdown uses the real parser
 * (packages/shared/src/codexMarkdownDirectives.ts).
 */
export function stripInlineMarks(text: string): string {
  if (!text.includes(OPENER)) return text;
  const lines = text.split("\n");
  const code = codeLines(lines);
  const kept: string[] = [];
  // A paragraph is scanned as one piece: a mark and a code span may run over its lines.
  let paragraph: string[] = [];
  const flush = () => {
    if (paragraph.length > 0) kept.push(stripParagraph(paragraph.join("\n")));
    paragraph = [];
  };
  lines.forEach((line, index) => {
    if (code[index] || line.trim() === "") {
      flush();
      kept.push(line);
    } else paragraph.push(line);
  });
  flush();
  return kept.join("\n");
}

/** One forward scan. */
function stripParagraph(text: string): string {
  if (!text.includes(OPENER)) return text;
  const kept: string[] = [];
  // Brackets open inside each open label.
  const labels: number[] = [];
  // Lengths of backtick runs that nothing closes any more: they are plain backticks.
  const unclosed = new Set<number>();
  for (let at = 0; at < text.length; ) {
    const start = at;
    const character = text.charAt(at);
    at += 1;
    if (character === "\\") at += 1;
    else if (character === "`") {
      at = runEnd(text, start);
      const end = unclosed.has(at - start) ? -1 : codeSpanEnd(text, at, at - start);
      if (end < 0) unclosed.add(at - start);
      else at = end;
    } else if (text.startsWith(OPENER, start)) {
      labels.push(0);
      at = start + OPENER.length;
      continue;
    } else {
      const open = labels.at(-1);
      if (open !== undefined && character === "[") labels[labels.length - 1] = open + 1;
      if (open !== undefined && character === "]") {
        if (open === 0) {
          labels.pop();
          if (text[at] === "{") {
            const end = text.indexOf("}", at);
            at = end < 0 ? text.length : end + 1;
          }
          continue;
        }
        labels[labels.length - 1] = open - 1;
      }
    }
    kept.push(text.slice(start, at));
  }
  return kept.join("");
}

function runEnd(text: string, from: number): number {
  let end = from;
  while (text[end] === "`") end += 1;
  return end;
}

/** Offset after the backtick run of `length` that closes a code span opened before `from`, or -1. */
function codeSpanEnd(text: string, from: number, length: number): number {
  for (let at = text.indexOf("`", from); at >= 0; ) {
    const end = runEnd(text, at);
    if (end - at === length) return end;
    at = text.indexOf("`", end);
  }
  return -1;
}
