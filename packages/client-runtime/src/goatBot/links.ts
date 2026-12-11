import { parseUrl } from "@goat2/shared/parseUrl";
/** A run of bot text: plain words, or a web address to open. */
export type GoatBotTextPart =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "link"; readonly text: string; readonly url: string };

const URL_PATTERN = /https?:\/\/[^\s<>"'`]+/gu;
/** Sentence punctuation that ends a sentence, not the address before it. */
const TRAILING_PUNCTUATION = /[.,;:!?'"。、]+$/u;

/** Drops a closing bracket the address never opened, as in "(see https://x.dev/a)". */
function trimUnbalanced(url: string, close: string, open: string): string {
  let result = url;
  while (result.endsWith(close) && result.split(open).length < result.split(close).length) {
    result = result.slice(0, -1);
  }
  return result;
}

function trimUrl(raw: string): string {
  let url = raw;
  for (;;) {
    const next = trimUnbalanced(
      trimUnbalanced(url.replace(TRAILING_PUNCTUATION, ""), ")", "("),
      "]",
      "[",
    );
    if (next === url) return url;
    url = next;
  }
}

/** Splits bot text into plain runs and http(s) links, keeping every character in order. */
export function splitGoatBotTextLinks(text: string): ReadonlyArray<GoatBotTextPart> {
  const parts: Array<GoatBotTextPart> = [];
  let cursor = 0;
  for (const match of text.matchAll(URL_PATTERN)) {
    const url = trimUrl(match[0]);
    if (parseUrl(url) === null) continue;
    const start = match.index;
    if (start > cursor) parts.push({ kind: "text", text: text.slice(cursor, start) });
    parts.push({ kind: "link", text: url, url });
    cursor = start + url.length;
  }
  if (cursor < text.length) parts.push({ kind: "text", text: text.slice(cursor) });
  return parts;
}

const MARKDOWN_CHARACTERS = /[*_`~[\]<>&\\$|@]|www\./iu;
const MARKDOWN_LINE_START =
  /^(?: {0,3}\t| {4}| {0,3}(?:#{1,6}(?:[ \t]|$)|>|[-+](?:[ \t]|$)|\d{1,9}[.)](?:[ \t]|$)|=+[ \t]*$|-+[ \t]*$))/mu;

/**
 * Whether bot text may hold Markdown. Text without it renders as written, which is what a parse
 * would show, so long histories skip parsing it; a false positive only costs that parse.
 */
export function hasGoatBotMarkdown(text: string): boolean {
  return (
    MARKDOWN_CHARACTERS.test(text) ||
    MARKDOWN_LINE_START.test(text) ||
    // Lowercase schemes are linked as plain text; GFM also links other casings.
    /https?:\/\//iu.test(text.replaceAll(/https?:\/\//gu, ""))
  );
}
