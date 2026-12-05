/** Android never repositions children after maxWidth clamps; wide blocks and ordered lists need definite width. */

const FENCED_CODE_BLOCK = /^ {0,3}(?:```|~~~)/m;
const ORDERED_LIST_ITEM = /^ {0,3}\d{1,9}[.)](?:[ \t]+|$)/;
const INDENTED_ORDERED_LIST_ITEM = /^( {4,})\d{1,9}[.)](?:[ \t]+|$)/;
const ANY_LIST_ITEM = /^( *)(?:[-+*]|\d{1,9}[.)])(?:[ \t]+|$)/;
const BLOCKQUOTE_PREFIX = /^ {0,3}>[ \t]?/;

export interface WideMarkdownBlockOptions {
  readonly includeOrderedLists?: boolean;
  readonly includeBlockquotes?: boolean;
}

function stripBlockquotePrefixes(line: string): string {
  if (!line.includes(">")) return line;
  let content = line;
  while (BLOCKQUOTE_PREFIX.test(content)) {
    content = content.replace(BLOCKQUOTE_PREFIX, "");
  }
  return content;
}

function isIndentedCodeLine(line: string): boolean {
  let column = 0;
  let index = 0;

  // Markdown tabs advance to the next four-column stop.
  while (index < line.length) {
    if (line[index] === " ") {
      column += 1;
    } else if (line[index] === "\t") {
      column += 4 - (column % 4);
    } else {
      break;
    }
    index += 1;
  }

  return column >= 4 && index < line.length && line[index] !== "\r";
}

function isTableDelimiterRow(line: string): boolean {
  if (!line.includes("|") || !line.includes("-")) {
    return false;
  }
  const trimmed = line.trim();
  return /^[|\-: \t]+$/.test(trimmed);
}

export function hasWideMarkdownBlock(
  text: string,
  options: WideMarkdownBlockOptions = {},
): boolean {
  if (FENCED_CODE_BLOCK.test(text)) {
    return true;
  }
  const checkBlockquotes = options.includeBlockquotes === true;
  const checkOrderedLists = options.includeOrderedLists !== false;
  const checkTables = text.includes("|");

  let previousNonEmptyLine: string | null = null;
  let start = 0;

  while (start <= text.length) {
    const nl = text.indexOf("\n", start);
    const end = nl === -1 ? text.length : nl;
    const rawLine = text.slice(start, end);
    start = nl === -1 ? text.length + 1 : nl + 1;

    if (checkBlockquotes && rawLine.includes(">") && BLOCKQUOTE_PREFIX.test(rawLine)) {
      return true;
    }
    if (checkTables && isTableDelimiterRow(rawLine)) {
      return true;
    }

    const line = stripBlockquotePrefixes(rawLine);
    if (isIndentedCodeLine(line)) {
      return true;
    }

    if (checkOrderedLists) {
      if (ORDERED_LIST_ITEM.test(line)) {
        return true;
      }
      const nestedMatch = INDENTED_ORDERED_LIST_ITEM.exec(line);
      if (nestedMatch?.[1] !== undefined && previousNonEmptyLine !== null) {
        const parentMatch = ANY_LIST_ITEM.exec(previousNonEmptyLine);
        if (parentMatch?.[1] !== undefined && parentMatch[1].length < nestedMatch[1].length) {
          return true;
        }
      }
      if (line.trim().length > 0) {
        previousNonEmptyLine = line;
      }
    }
  }

  return false;
}
