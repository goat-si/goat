import { unicodePunctuation } from "micromark-util-character";
import type { Code, Construct, TokenizeContext } from "micromark-util-types";
import remarkCjkFriendly from "remark-cjk-friendly/parseOnly";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { type Processor } from "unified";

const CJK = /[\p{Script=Hangul}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Han}]/u;
// Micromark exposes a UTF-16 unit at either edge. Reassemble a supplementary
// ideograph only when the adjacent unit is a surrogate.
function neighbour(context: TokenizeContext, code: Code, previous: boolean): Code {
  if (code === null || code < 0xd800 || code > 0xdfff) return code;
  const here = context.now();
  const index = here._bufferIndex;
  if (index < (previous ? 2 : 0)) return code;
  const start = previous ? { ...here, _bufferIndex: index - 2 } : here;
  const end = previous ? here : { ...here, _bufferIndex: index + 2 };
  const pair = context.sliceSerialize({ start, end }).codePointAt(0);
  return pair !== undefined && pair >= 0x10000 ? pair : code;
}

function cjk(code: Code): boolean {
  return code !== null && code > 127 && CJK.test(String.fromCodePoint(code));
}

// Keep micromark's escapes, pairing, rule of three, GFM options and source positions.
// Only its inline tokenizer sees these runs, never a code span or link destination.
function withCjkFlanking(construct: Construct): Construct {
  return {
    ...construct,
    tokenize(effects, ok, nok) {
      const before = neighbour(this, this.previous, true);
      return construct.tokenize.call(
        this,
        effects,
        (after) => {
          const token = this.events.at(-1)?.[1];
          if (
            token &&
            (construct.name === "attention" || token.end.offset - token.start.offset === 2)
          ) {
            const next = neighbour(this, after, false);
            if (cjk(before) && unicodePunctuation(next)) token._open = true;
            if (cjk(next) && unicodePunctuation(before)) token._close = true;
          }
          return ok(after);
        },
        nok,
      );
    },
  };
}

/** Install after GFM. The existing CJK plugin handles stars, but excludes intraword
 * underscores and does not participate in the GFM strikethrough tokenizer. */
export function remarkCjkEmphasis(this: Processor) {
  remarkCjkFriendly.call(this);
  for (const extension of this.data().micromarkExtensions ?? []) {
    const text = extension.text;
    if (!text) continue;
    for (const [code, name] of [
      [95, "attention"],
      [126, "strikethrough"],
    ] as const) {
      const entry = text[code];
      if (!entry) continue;
      const wrap = (construct: Construct) =>
        construct.name === name ? withCjkFlanking(construct) : construct;
      text[code] = Array.isArray(entry) ? entry.map(wrap) : wrap(entry);
    }
  }
}

/** A closed formula that a math-enabled display parser typesets verbatim, with its delimiter widths. */
export type MarkdownFormula = { start: number; end: number; open: number; close: number };
/**
 * What a display parser typesets: its closed formulas, and the dollars it reads as text
 * (offsets into markdown). Any other dollar may still start a formula.
 */
export type MarkdownMath = {
  formulas: ReadonlyArray<MarkdownFormula>;
  textDollars: ReadonlySet<number>;
};

