// A preview can start with an entire chat message or end halfway through a Markdown span.
export const PREVIEW_PREFIX = 512;

function prefix(text: string, limit: number): string {
  if (text.length <= limit) return text;
  const last = text.charCodeAt(limit - 1);
  return text.slice(0, last >= 0xd800 && last <= 0xdbff ? limit - 1 : limit);
}

/** Shell contracts allow 160 UTF-16 units. Remove destinations and markers before clipping. */
export function threadAnswerPreview(text: string): string {
  return prefix(goatBotPreviewText(text), 160).trimEnd();
}

/** One forward scan. Only the bounded prefix is read, including for unfinished links and fences. */
export function goatBotPreviewText(markdown: string): string {
  const text = prefix(markdown, PREVIEW_PREFIX);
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
  let bracket = -1;
  // Output slots let a later delimiter remove its opener without searching backwards.
  let emphasis = -1;
  let italic = -1;
  let autoLink = false;
  for (let i = 0; i < text.length;) {
    const c = text[i]!;
    if (/\s/.test(c)) {
      space = parts.length > 0;
      if (c === "\n" || c === "\r") lineStart = true;
      i++;
      continue;
    }
    if (lineStart && (text.startsWith("```", i) || text.startsWith("~~~", i)) && (!fence || fence === c)) {
      fence = fence ? "" : c;
      while (i < text.length && text[i] !== "\n" && text[i] !== "\r") i++;
      continue;
    }
    if (!fence && !ticks && (lineStart || (space && text[i - 2] === ":" && c === "-"))) {
      rule.lastIndex = block.lastIndex = i;
      if (rule.test(text) || block.test(text)) {
        // A quote can contain another block. Never rescan the remaining line for each list marker.
        lineStart = c === ">";
        i = rule.lastIndex || block.lastIndex;
        continue;
      }
    }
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
      ticks = ticks === 0 ? i - start : ticks === i - start ? 0 : ticks;
      continue;
    }
    if (!fence && !ticks) {
      if (c === "|") {
        space = parts.length > 0;
        continue;
      }
      if (c === "]" && bracket >= 0 && text[i] === "(") {
        parts[bracket] = "";
        bracket = -1;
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
      if (c === "]") bracket = -1;
      if (c === "<" && (text.startsWith("https://", i) || text.startsWith("http://", i))) {
        autoLink = true;
        continue;
      }
      if (c === ">" && autoLink) {
        autoLink = false;
        continue;
      }
      if (c === "*" || c === "_" || c === "~") {
        while (text[i] === c) i++;
        const insideWord = /\w/.test(text[start - 1] ?? "") && /\w/.test(text[i] ?? "");
        if (!insideWord && i - start >= 2) continue;
        if (!insideWord && c !== "~") {
          const open = c === "*" ? emphasis : italic;
          if (open >= 0 && !space) {
            parts[open] = "";
            if (c === "*") emphasis = -1;
            else italic = -1;
            continue;
          }
          if ((space || !parts.length || /[([{"'“‘]/.test(text[start - 1] ?? "")) && /\S/.test(text[i] ?? "")) {
            const position = parts.length + Number(space);
            if (c === "*") emphasis = position;
            else italic = position;
          }
        }
      }
    }
    if (space) parts.push(" ");
    space = false;
    if (!fence && !ticks && (c === "[" || (c === "!" && text[i] === "["))) {
      bracket = parts.length;
      if (c === "!") i++;
    }
    if (!fence && !ticks && c === "\\" && /[\\`*_{}[\]()#+\-.!|~>]/.test(text[i] ?? "")) {
      parts.push(text[i++]!);
    } else {
      parts.push(text.slice(start, i));
    }
  }
  return parts.join("");
}
