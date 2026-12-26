// Is the text of an approval all of it? A person approves only what is shown whole. The host cuts a request's summary at
// NEEDS_YOU_SUMMARY_MAX_CHARS, an older one without a mark (goat2-host-core engine_events.rs), a newer one at a space and
// with an ellipsis, and then puts the whole text in front of the context (shown_ask in goat2-host-mcp-dispatch
// mcp_ops/attachments_requests.rs). The log keeps only the start and the end of a very long item text and says how much it
// left out (goat2-thread-store blob/fit.rs).
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";

const MARK = "…";
const LEFT_OUT = /\n… \[\d+ bytes left out\] …\n/;

/** At the limit, or marked. The host's mark can come up to a fifth before the limit; a short text's own ellipsis is no mark. */
function mayBeCut(text: string, max: number): boolean {
  const length = Array.from(text).length;
  return length >= max || (length >= max / 2 && text.endsWith(MARK));
}

/** The context has the text that the summary begins, goes on after it and is not cut itself. */
function holdsWhole(context: string, summary: string): boolean {
  if (mayBeCut(context, REQUEST_CONTEXT_MAX_CHARS)) return false;
  const head = summary.endsWith(MARK) ? summary.slice(0, -MARK.length) : summary;
  const at = context.indexOf(head);
  return at >= 0 && context.slice(at + head.length).trim() !== "";
}

export interface AskText {
  /** What is asked: the summary, or the context when only that has all of it. */
  readonly text: string;
  /** What the asker added. Null when the text has it already. */
  readonly note: string | null;
  /** The end of the text may be missing. */
  readonly cut: boolean;
}

/** What a request without its item asks. Both texts as the host sent them: a trimmed one can be one character under the limit. */
export function askText(summary: string, context: string | null | undefined): AskText {
  const note = context?.trim() ? context : null;
  if (!mayBeCut(summary, NEEDS_YOU_SUMMARY_MAX_CHARS)) return { text: summary, note, cut: false };
  if (note !== null && holdsWhole(note, summary)) return { text: note, note: null, cut: false };
  return { text: summary, note, cut: true };
}

/** The log left out the middle of this item's text. */
export function promptWasCut(prompt: string | null | undefined): boolean {
  return prompt !== null && prompt !== undefined && LEFT_OUT.test(prompt);
}
