// Mirrors the mobile composer Markdown code-context scanner.
function stripContainerPrefixes(
  text: string,
  lineStart: number,
  lineEnd: number,
  stripLists: boolean,
  listIndent: number,
): { pos: number; quoteDepth: number; listIndent: number } {
  let p = lineStart;
  let quoteDepth = 0;
  let nextListIndent = 0;
  const maxLeadingSpaces = stripLists ? 3 : listIndent + 3;
  while (p < lineEnd) {
    let s = p;
    let spaces = 0;
    const limit = p === lineStart ? maxLeadingSpaces : 3;
    while (s < lineEnd && text[s] === " " && spaces < limit) {
      s += 1;
      spaces += 1;
    }
    if (s < lineEnd && text[s] === ">") {
      quoteDepth += 1;
      p = s + 1;
      if (p < lineEnd && (text[p] === " " || text[p] === "\t")) p += 1;
      continue;
    }
    if (
      stripLists &&
      s < lineEnd &&
      (text[s] === "-" || text[s] === "*" || text[s] === "+") &&
      s + 1 < lineEnd &&
      (text[s + 1] === " " || text[s + 1] === "\t")
    ) {
      p = s + 2;
      nextListIndent = p - lineStart;
      continue;
    }
    if (stripLists && s < lineEnd && text[s]! >= "0" && text[s]! <= "9") {
      let d = s;
      while (d < lineEnd && d - s < 9 && text[d]! >= "0" && text[d]! <= "9") d += 1;
      if (
        d < lineEnd &&
        (text[d] === "." || text[d] === ")") &&
        d + 1 < lineEnd &&
        (text[d + 1] === " " || text[d + 1] === "\t")
      ) {
        p = d + 2;
        nextListIndent = p - lineStart;
        continue;
      }
    }
    p = s;
    break;
  }
  return { pos: p, quoteDepth, listIndent: nextListIndent };
}

export function isCursorInMarkdownCodeContext(text: string, cursorInput: number): boolean {
  const cursor = Number.isFinite(cursorInput)
    ? Math.max(0, Math.min(text.length, Math.floor(cursorInput)))
    : text.length;
  if (cursor <= 0) return false;

  let fenceChar: "`" | "~" | null = null;
  let fenceLength = 0;
  let fenceQuoteDepth = 0;
  let fenceListIndent = 0;
  let inlineBacktickLength = 0;
  let i = 0;

  while (i < cursor) {
    const atLineStart = i === 0 || text[i - 1] === "\n";
    if (atLineStart) {
      let lineEnd = text.indexOf("\n", i);
      if (lineEnd === -1) lineEnd = text.length;

      // Blank line resets any unclosed inline code span (paragraph break).
      if (fenceChar === null && inlineBacktickLength > 0 && i > 0) {
        let p = i;
        while (p < lineEnd && (text[p] === " " || text[p] === "\t" || text[p] === "\r")) {
          p += 1;
        }
        if (p === lineEnd && lineEnd < cursor) {
          inlineBacktickLength = 0;
          i = lineEnd + 1;
          continue;
        }
      }

      if (inlineBacktickLength === 0) {
        // Strip CommonMark container prefixes (block quotes `> `, bullet/ordered list markers)
        // plus up to 3 leading spaces so fenced code blocks inside quotes/lists are recognized.
        let stripped = stripContainerPrefixes(
          text,
          i,
          lineEnd,
          fenceChar === null,
          fenceListIndent,
        );
        // In CommonMark, a fenced code block inside a block quote terminates when the
        // enclosing block quote ends (fewer `>` markers than when the fence opened).
        if (fenceChar !== null && fenceQuoteDepth > 0 && stripped.quoteDepth < fenceQuoteDepth) {
          fenceChar = null;
          fenceLength = 0;
          fenceQuoteDepth = 0;
          fenceListIndent = 0;
          stripped = stripContainerPrefixes(text, i, lineEnd, true, 0);
        }
        const p = stripped.pos;
        const marker = text[p];
        if (fenceChar !== null) {
          // Check for closing fence of same character and >= opening length.
          if (marker === fenceChar) {
            let run = 0;
            while (p + run < lineEnd && text[p + run] === fenceChar) run += 1;
            if (run >= fenceLength) {
              let tail = p + run;
              while (
                tail < lineEnd &&
                (text[tail] === " " || text[tail] === "\t" || text[tail] === "\r")
              ) {
                tail += 1;
              }
              if (tail === lineEnd) {
                // Closing fence line ends the block once the cursor is past its newline.
                if (lineEnd >= cursor) return true;
                fenceChar = null;
                fenceLength = 0;
                fenceQuoteDepth = 0;
                fenceListIndent = 0;
                i = lineEnd + 1;
                continue;
              }
            }
          }
          // Still inside the fenced block; skip to next line.
          if (lineEnd >= cursor) return true;
          i = lineEnd + 1;
          continue;
        } else if (marker === "`" || marker === "~") {
          let run = 0;
          while (p + run < lineEnd && text[p + run] === marker) run += 1;
          if (run >= 3) {
            const infoStart = p + run;
            const hasBacktickInInfo =
              marker === "`" && text.slice(infoStart, lineEnd).includes("`");
            if (!hasBacktickInInfo) {
              fenceChar = marker;
              fenceLength = run;
              fenceQuoteDepth = stripped.quoteDepth;
              fenceListIndent = stripped.listIndent;
              if (lineEnd >= cursor) return true;
              i = lineEnd + 1;
              continue;
            }
          }
        }
      }
    }

    const ch = text[i] ?? "";
    if (inlineBacktickLength === 0) {
      if (ch === "\\" && i + 1 < cursor) {
        i += 2;
        continue;
      }
      if (ch === "`") {
        let run = 0;
        while (i + run < cursor && text[i + run] === "`") run += 1;
        inlineBacktickLength = run;
        i += run;
        continue;
      }
    } else if (ch === "`") {
      let run = 0;
      while (i + run < cursor && text[i + run] === "`") run += 1;
      if (run === inlineBacktickLength) {
        inlineBacktickLength = 0;
      }
      i += run;
      continue;
    }

    i += 1;
  }

  return fenceChar !== null || inlineBacktickLength > 0;
}
