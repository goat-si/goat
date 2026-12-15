// Feed the installed MD4C fork a display copy. Source, link targets and code remain authored.
// Pair one candidate at a time so failed openers cannot trigger repeated suffix searches.
// Match container prefixes before treating indentation as code. Keep autolinks and
// destinations opaque because MD4C preserves backslashes in those URLs.
const tokens = /^[ \t]*(?:>[ \t]*|(?:[-+*]|\d{1,9}[.)])[ \t]+)*(`{3,}|~{3,})([^\n]*)|^(?: {4}|\t)[^\n]*|\n[ \t]*\n|<[^\s<>`]+[:@][^\s<>`]*>|(?:https?:\/\/|www\.)[^\s<>`]+|\]\((?:\\.|[^()\\\n]|\([^()\\\n]*\))*\)|`+|\\.|\$+/gim;
const adjacent = /[\p{L}\p{N}]/u;

function accepts(body: string, single: boolean, after: string): boolean {
  if (!body.trim() || body.length > 4096 || /^(?:\*\*|__|~~)/.test(body)) return false;
  return !single || (!/^\s|\s$|[\r\n]/.test(body) && !/^[a-zA-Z0-9_]/.test(after)
    && !/^(?:loop|cxc-loop|goat:[\w-]+|[A-Z_][A-Z0-9_]+)(?:\s+[a-zA-Z]+)*$/.test(body));
}

export function nativeMathMarkdown(source: string): string {
  if (!/\$|\\[()[\]]/.test(source)) return source;
  let start = 0;
  let result = "";
  let fence = "";
  let ticks = 0;
  let open: { at: number; mark: string; close: string } | undefined;
  function replace(at: number, mark: string, value: string) {
    result += source.slice(start, at) + value;
    start = at + mark.length;
  }
  function literal(at: number, mark: string) {
    replace(at, mark, mark.startsWith("$") ? "\\$".repeat(mark.length) : "\\" + mark);
  }
  function reject() {
    if (open) literal(open.at, open.mark);
    open = undefined;
  }
  for (const match of source.matchAll(tokens)) {
    const mark = match[0];
    const at = match.index;
    const marker = match[1];
    if (marker && !ticks) {
      reject();
      if (!fence) fence = marker;
      else if (marker.startsWith(fence) && !match[2]!.trim()) fence = "";
      continue;
    }
    if (fence) continue;
    if (mark.startsWith("`")) {
      reject();
      if (!ticks || ticks === mark.length) ticks = ticks ? 0 : mark.length;
      continue;
    }
    if (ticks) continue;
    if ((open?.mark === "$$" || open?.mark === "\\[") && /^[ \t]/.test(mark)) continue;
    if (mark.startsWith("\\") && !/^\\[()[\]]$/.test(mark)) continue;
    if (!mark.startsWith("$") && !mark.startsWith("\\")) {
      reject();
      continue;
    }
    if (open && mark === open.close) {
      const body = source.slice(open.at + open.mark.length, at);
      const after = source[at + mark.length] ?? "";
      if (accepts(body, mark === "$", after)) {
        // MD4C requires punctuation/whitespace around dollar pairs, e.g. it misses "$x$는".
        if (mark.startsWith("$") && (adjacent.test(after) || adjacent.test(source[open.at - 1] ?? ""))) {
          replace(open.at, open.mark, mark === "$" ? "\\(" : "\\[");
          replace(at, mark, mark === "$" ? "\\)" : "\\]");
        }
        open = undefined;
        continue;
      }
    }
    reject();
    if (mark === "$" || mark === "$$" || mark === "\\(" || mark === "\\[") {
      open = { at, mark, close: mark === "\\(" ? "\\)" : mark === "\\[" ? "\\]" : mark };
    } else literal(at, mark);
  }
  reject();
  return start ? result + source.slice(start) : source;
}
