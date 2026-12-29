import { stripCitationTags } from "./citationTags.ts";
import { stripInlineMarks } from "./inlineMarkText.ts";

export { stripCitationTags };

// A preview can start with an entire chat message or end halfway through a Markdown span.
const PREVIEW_PREFIX = 512;

export function previewPrefix(text: string, limit = PREVIEW_PREFIX): string {
  if (text.length <= limit) return text;
  const last = text.charCodeAt(limit - 1);
  return text.slice(0, last >= 0xd800 && last <= 0xdbff ? limit - 1 : limit);
}

/** Shell contracts allow 160 UTF-16 units. Remove destinations and markers before clipping. */
export function threadAnswerPreview(text: string): string {
  return previewPrefix(goatBotPreviewText(text), 160).trimEnd();
}

/** One forward scan. Only the bounded prefix is read, including for unfinished links and fences. */
export function goatBotPreviewText(markdown: string): string {
  return scanPreview(markdown, false);
}

/** Expandable cards retain their original line boxes unless actual markup was removed. */
export function expandableSummary(markdown: string): string {
  return scanPreview(markdown, true) || markdown;
}

function scanPreview(markdown: string, preservePlain: boolean): string {
  const prefix = previewPrefix(markdown);
  const text = stripCitationTags(stripInlineMarks(prefix));
  let formatted = text !== prefix;
  if (!text) return "";
  const block = /(?:>[ \t]*|#{1,6}[ \t]+|(?:[-*+]|\d{1,9}[.)])[ \t]+(?:\[[ xX]\][ \t]+)?)/y;
  const rule = /(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,}|\|?(?:[ \t]*:?-{3,}:?[ \t]*\|)+(?:[ \t]*:?-+:?)?[ \t]*)$/my;
  // Consume unmarked prose in runs (including interior single spaces).
  const prose = /[^\s\\`*_~[\]!|<>]+(?: (?!- )[^\s\\`*_~[\]!|<>]+)*/y;
  const parts: string[] = [];
  let space = false;
  let lineStart = true;
  let fence = "";
  let ticks = 0;
  const brackets: number[] = [];
  // Output slots let a later delimiter remove its opener without searching backwards.
  const open: Record<string, number | undefined> = {};
  let tableRow = false;
  let autoLink = false;
  for (let i = 0; i < text.length;) {
    const c = text.charAt(i);
    if (/\s/.test(c)) {
      space = parts.length > 0;
      if (c === "\n" || c === "\r") lineStart = true;
      i++;
      continue;
    }
    if (lineStart && (text.startsWith("```", i) || text.startsWith("~~~", i)) && (!fence || fence === c)) {
      formatted = true;
      fence = fence ? "" : c;
      while (i < text.length && text[i] !== "\n" && text[i] !== "\r") i++;
      continue;
    }
    if (!fence && !ticks && (lineStart || (space && text[i - 2] === ":" && c === "-"))) {
      rule.lastIndex = block.lastIndex = i;
      if (rule.test(text) || block.test(text)) {
        formatted = true;
        // A quote can contain another block. Never rescan the remaining line for each list marker.
        lineStart = c === ">";
        i = rule.lastIndex || block.lastIndex;
        continue;
      }
    }
    if (lineStart) tableRow = c === "|" && text[i + 1] !== "|";
    lineStart = false;
    prose.lastIndex = i;
    if (prose.test(text)) {
      if (space) parts.push(" ");
      space = false;
      parts.push(text.slice(i, prose.lastIndex));
      i = prose.lastIndex;
      continue;
    }
    const start = i++;
    if (!fence && c === "`") {
      while (text[i] === c) i++;
      formatted = true;
      ticks = ticks === 0 ? i - start : ticks === i - start ? 0 : ticks;
      continue;
    }
    if (!fence && !ticks) {
      if (c === "|" && tableRow) {
        formatted = true;
        space = parts.length > 0;
        continue;
      }
      const bracket = c === "]" ? brackets.pop() : undefined;
      if (bracket !== undefined && text[i] === "(") {
        formatted = true;
        // Empty alt text must not leave a second space between the surrounding words.
        if (bracket === parts.length - 1) {
          parts.pop();
          if (parts.at(-1) === " ") {
            parts.pop();
            space = true;
          }
        } else {
          parts[bracket] = "";
        }
        let depth = 1;
        i++;
        while (i < text.length && depth) {
          const ch = text[i++];
          if (ch === "\\") i++;
          else if (ch === "(") depth++;
          else if (ch === ")") depth--;
        }
        continue;
      }
      if (c === "<" && (text.startsWith("https://", i) || text.startsWith("http://", i))) {
        formatted = true;
        autoLink = true;
        continue;
      }
      if (c === ">" && autoLink) {
        autoLink = false;
        continue;
      }
      if (c === "*" || c === "_" || c === "~") {
        while (text[i] === c) i++;
        const marker = text.slice(start, i);
        const before = text.charAt(start - 1);
        const after = text.charAt(i);
        const paired = open[marker];
        if (paired !== undefined && !space && !(c === "_" && /\w/.test(after))) {
          formatted = true;
          parts[paired] = "";
          open[marker] = undefined;
          continue;
        }
        // Require a left boundary. Keep literal math, globs and unmatched identifier prefixes.
        if ((space || !parts.length || /[([{"'“‘:：]/.test(before)) && /\S/.test(after) &&
            (c !== "~" || marker.length === 2) && marker.length <= 3) {
          open[marker] = parts.length + Number(space);
          // A bold span often runs past the end of a streamed prefix. Keep filesystem globs.
          if ((marker === "**" || marker === "***") && after !== "/") {
            formatted = true;
            if (space) parts.push(" ");
            space = false;
            parts.push("");
            continue;
          }
        }
      }
    }
    if (space) parts.push(" ");
    space = false;
    if (!fence && !ticks && (c === "[" || (c === "!" && text[i] === "["))) {
      brackets.push(parts.length);
      if (c === "!") i++;
    }
    if (!fence && !ticks && c === "\\" && /[\\`*_{}[\]()#+\-.!|~>]/.test(text[i] ?? "")) {
      formatted = true;
      parts.push(text.charAt(i++));
    } else {
      parts.push(text.slice(start, i));
    }
  }
  return preservePlain && !formatted ? markdown : parts.join("");
}
