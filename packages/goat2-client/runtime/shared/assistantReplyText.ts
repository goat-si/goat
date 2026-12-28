// Whether an assistant message reads as a substantive reply or as thin narration: the rule every client uses to keep
// replies visible when a turn folds. It mirrors is_substantive_assistant_reply_text in
// crates/goat2-contracts/src/turn_item/assistant_reply.rs, which the host's replay folding and the ACP engine use.
import { JS_WHITESPACE, trimEdgeChars } from "@goat2/client/linear-text";

/** An assistant message shorter than this many characters (after trimming), with no heading, fenced code, table row or
 * list item, is thin narration ("Done.", "Checking files."). */
export const THIN_ASSISTANT_REPLY_CHARS = 260;

// Trimmed at both ends and at every line start: JavaScript's \s plus U+0085 (next line), the same set as Rust's
// char::is_whitespace plus U+FEFF (byte order mark) on the host.
const EDGE_SPACE = `${JS_WHITESPACE}\u0085`;
const STRUCTURED_LINE = /^[\s\u0085\uFEFF]*(?:#|```|\||[-*+] |\d+\. )/;

/** True when `text` is a substantive reply: at least {@link THIN_ASSISTANT_REPLY_CHARS} characters once trimmed, or a line
 * that starts a heading, fenced code, a table row, a list item or a numbered item. */
export function isSubstantiveAssistantReplyText(text: string): boolean {
  const trimmed = trimEdgeChars(text, EDGE_SPACE);
  return [...trimmed].length >= THIN_ASSISTANT_REPLY_CHARS || trimmed.split(/\r\n|\n|\r/).some((line) => STRUCTURED_LINE.test(line));
}
