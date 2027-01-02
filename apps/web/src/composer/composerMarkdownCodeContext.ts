// Adapted from the mobile composer Markdown scanner for literal text in ProseMirror.
type FenceContainer = { kind: "quote" } | { kind: "list"; indent: number };

function stripContainerPrefixes(
  text: string,
  lineStart: number,
  lineEnd: number,
): { pos: number; containers: FenceContainer[] } {
  let p = lineStart;
  const containers: FenceContainer[] = [];
  while (p < lineEnd) {
    let s = p;
    let spaces = 0;
    while (s < lineEnd && text[s] === " " && spaces < 3) {
      s += 1;
      spaces += 1;
    }
    if (s < lineEnd && text[s] === ">") {
      containers.push({ kind: "quote" });
      p = s + 1;
      if (p < lineEnd && (text[p] === " " || text[p] === "\t")) p += 1;
      continue;
    }
    if (
      s < lineEnd &&
      (text[s] === "-" || text[s] === "*" || text[s] === "+") &&
      s + 1 < lineEnd &&
      (text[s + 1] === " " || text[s + 1] === "\t")
    ) {
      containers.push({ kind: "list", indent: s + 2 - p });
      p = s + 2;
      continue;
    }
    const digit = text[s];
    if (s < lineEnd && digit !== undefined && digit >= "0" && digit <= "9") {
      let d = s;
      while (d < lineEnd && d - s < 9) {
        const next = text[d];
        if (next === undefined || next < "0" || next > "9") break;
        d += 1;
      }
      if (
        d < lineEnd &&
        (text[d] === "." || text[d] === ")") &&
        d + 1 < lineEnd &&
        (text[d + 1] === " " || text[d + 1] === "\t")
      ) {
        containers.push({ kind: "list", indent: d + 2 - p });
        p = d + 2;
        continue;
      }
    }
    p = s;
    break;
  }
  return { pos: p, containers };
}

// A fence ends when any enclosing list or quote ends. Blank list-item lines may
// omit indentation, but a blank line still needs every enclosing quote marker.
function fenceContentStart(text: string, start: number, end: number, containers: FenceContainer[]): number | null {
  let p = start;
  for (const [i, container] of containers.entries()) {
    if (container.kind === "list") {
      let spaces = 0;
      while (p < end && text[p] === " " && spaces < container.indent) {
        p += 1;
        spaces += 1;
      }
      if (spaces < container.indent) {
        if (/^[ \t\r]*$/.test(text.slice(p, end))) {
          return containers.slice(i + 1).some((next) => next.kind === "quote") ? null : end;
        }
        return null;
      }
    } else {
      let spaces = 0;
      while (p < end && text[p] === " " && spaces < 3) {
        p += 1;
        spaces += 1;
      }
      if (text[p] !== ">") return null;
      p += 1;
      if (text[p] === " " || text[p] === "\t") p += 1;
    }
  }
  const content = p;
  while (p < end && text[p] === " " && p - content < 3) p += 1;
  return p;
}

export function isCursorInMarkdownCodeContext(text: string, cursorInput: number): boolean {
  const cursor = Number.isFinite(cursorInput)
    ? Math.max(0, Math.min(text.length, Math.floor(cursorInput)))
    : text.length;
  if (cursor <= 0) return false;

  let fenceChar: "`" | "~" | null = null;
  let fenceLength = 0;
  let fenceContainers: FenceContainer[] = [];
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
        let p: number | null = fenceChar === null ? null : fenceContentStart(text, i, lineEnd, fenceContainers);
        if (p === null) {
          fenceChar = null;
          const opening = stripContainerPrefixes(text, i, lineEnd);
          fenceContainers = opening.containers;
          p = opening.pos;
        }
        const marker: string | undefined = text[p];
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
                fenceContainers = [];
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

export interface MarkdownCodeRange {
  readonly start: number;
  readonly end: number;
}

function isBlankSlice(text: string, from: number, to: number): boolean {
  for (let p = from; p < to; p += 1) {
    const ch = text[p];
    if (ch !== " " && ch !== "\t" && ch !== "\r") return false;
  }
  return true;
}

function countCharRun(text: string, from: number, to: number, ch: string): number {
  let run = 0;
  while (from + run < to && text[from + run] === ch) run += 1;
  return run;
}

interface FenceScanState {
  char: "`" | "~" | null;
  length: number;
  containers: FenceContainer[];
  start: number;
}

function stepFenceAtLine(
  text: string,
  lineStart: number,
  lineEnd: number,
  fence: FenceScanState,
  ranges: MarkdownCodeRange[],
): boolean {
  let p: number | null = fence.char === null ? null : fenceContentStart(text, lineStart, lineEnd, fence.containers);
  if (p === null) {
    if (fence.char !== null) {
      ranges.push({ start: fence.start, end: lineStart });
      fence.char = null;
      fence.start = -1;
    }
    const opening = stripContainerPrefixes(text, lineStart, lineEnd);
    fence.containers = opening.containers;
    p = opening.pos;
  }
  const marker = text[p];
  if (fence.char !== null) {
    const run = marker === fence.char ? countCharRun(text, p, lineEnd, fence.char) : 0;
    if (run >= fence.length && isBlankSlice(text, p + run, lineEnd)) {
      ranges.push({ start: fence.start, end: lineEnd });
      fence.char = null;
      fence.length = 0;
      fence.containers = [];
      fence.start = -1;
    }
    return true;
  }
  if (marker !== "`" && marker !== "~") return false;
  const run = countCharRun(text, p, lineEnd, marker);
  if (run < 3 || (marker === "`" && text.slice(p + run, lineEnd).includes("`"))) return false;
  fence.char = marker;
  fence.length = run;
  fence.start = lineStart;
  return true;
}

/** Single-pass O(N) collector of fenced code block and inline backtick spans in Markdown text. */
export function collectMarkdownCodeRanges(text: string): ReadonlyArray<MarkdownCodeRange> {
  const len = text.length;
  if (len === 0) return [];
  const ranges: MarkdownCodeRange[] = [];
  const fence: FenceScanState = { char: null, length: 0, containers: [], start: -1 };
  let inlineBacktickLength = 0;
  let inlineStart = -1;
  let i = 0;

  while (i < len) {
    if (i === 0 || text[i - 1] === "\n") {
      const nl = text.indexOf("\n", i);
      const lineEnd = nl === -1 ? len : nl;
      if (fence.char === null && inlineBacktickLength > 0 && i > 0 && isBlankSlice(text, i, lineEnd)) {
        ranges.push({ start: inlineStart, end: lineEnd });
        inlineBacktickLength = 0;
        inlineStart = -1;
        i = lineEnd + 1;
        continue;
      }
      if (inlineBacktickLength === 0 && stepFenceAtLine(text, i, lineEnd, fence, ranges)) {
        i = lineEnd + 1;
        continue;
      }
    }

    const ch = text[i] ?? "";
    if (inlineBacktickLength === 0) {
      if (ch === "\\" && i + 1 < len) {
        i += 2;
        continue;
      }
      if (ch === "`") {
        inlineBacktickLength = countCharRun(text, i, len, "`");
        inlineStart = i;
        i += inlineBacktickLength;
        continue;
      }
    } else if (ch === "`") {
      const run = countCharRun(text, i, len, "`");
      if (run === inlineBacktickLength) {
        ranges.push({ start: inlineStart, end: i + run });
        inlineBacktickLength = 0;
        inlineStart = -1;
      }
      i += run;
      continue;
    }

    i += 1;
  }

  if (fence.char !== null && fence.start !== -1) ranges.push({ start: fence.start, end: len });
  if (inlineBacktickLength > 0 && inlineStart !== -1) ranges.push({ start: inlineStart, end: len });
  return ranges;
}
