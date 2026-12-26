// Is the text of an approval all of it? The host cuts a request's summary at NEEDS_YOU_SUMMARY_MAX_CHARS without a mark
// (goat2-host-core engine_events.rs), and the log keeps only the start and the end of a very long item text
// (goat2-thread-store blob/fit.rs, which says how much it left out). A person approves only what is shown whole.
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";

const LEFT_OUT = /\n… \[\d+ bytes left out\] …\n/;

const length = (text: string): number => Array.from(text).length;

/** A summary at the limit may miss its end, unless the request's own note repeats it and goes on whole. */
export function summaryMayBeCut(summary: string, context?: string | null): boolean {
  if (length(summary) < NEEDS_YOU_SUMMARY_MAX_CHARS) return false;
  return !(context && length(context) < REQUEST_CONTEXT_MAX_CHARS && context.length > summary.length && context.includes(summary));
}

/** The log left out the middle of this item's text. */
export function promptWasCut(prompt: string | null | undefined): boolean {
  return prompt !== null && prompt !== undefined && LEFT_OUT.test(prompt);
}
