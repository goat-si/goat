// Is the text of an approval all of it? A person approves only what is shown whole. The host cuts a request's summary at
// NEEDS_YOU_SUMMARY_MAX_CHARS, an older one without a mark (goat2-host-core engine_events.rs), a newer one at a space and
// with an ellipsis, and then puts the whole text in front of the context (shown_ask in goat2-host-mcp-dispatch
// mcp_ops/attachments_requests.rs). The log keeps only the start and the end of a very long item text and says how much it
// left out (goat2-thread-store blob/fit.rs). Pi cuts the end of a long input and says so (toolInputSummary in
// goat2-engine-sdk src/pi/pi-goat-mcp-extension.ts).
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";

const MARK = "…";
const LEFT_OUT = /(^|\n)… \[\d+ bytes left out\] …(\n|$)/;
const LEFT_OUT_BY_PI = /\n\.\.\. \d+ more characters not shown \(sha256 [0-9a-f]{64}\)$/;

/** At the limit, or marked. The host's mark can come up to a fifth before the limit; a short text's own ellipsis is no mark. */
function mayBeCut(text: string, max: number): boolean {
  const length = Array.from(text).length;
  return length >= max || (length >= max / 2 && text.endsWith(MARK));
}

/** The context may miss its end. */
const contextMayBeCut = (context: string | null | undefined): boolean => mayBeCut(context ?? "", REQUEST_CONTEXT_MAX_CHARS);

export interface AskText {
  /** What is asked: the summary, or the context when that begins with all of it. */
  readonly text: string;
  /** What the asker added. Null when the text has it already. */
  readonly note: string | null;
  /** The end of the text or of the note may be missing. */
  readonly cut: boolean;
}

/**
 * What a request without its item asks. Both texts as the host sent them: a trimmed one can be one character under the limit.
 * Only the mark of a newer host says that the context has the whole text. The context of an older one is the agent's own, and
 * could repeat the start of a command and go on with something else.
 */
export function askText(summary: string, context: string | null | undefined): AskText {
  const note = context?.trim() ? context : null;
  if (contextMayBeCut(note)) return { text: summary, note, cut: true };
  if (!mayBeCut(summary, NEEDS_YOU_SUMMARY_MAX_CHARS)) return { text: summary, note, cut: false };
  if (note === null || !summary.endsWith(MARK)) return { text: summary, note, cut: true };
  const head = summary.slice(0, -MARK.length);
  const at = note.indexOf(head);
  if (at < 0 || note.slice(at + head.length).trim() === "") return { text: summary, note, cut: true };
  // The host leaves the agent's detail as it is when it has the whole text already. That can come later in it: show both.
  return at === 0 ? { text: note, note: null, cut: false } : { text: summary, note, cut: false };
}

/** The engine never sent the end of this text, so nobody can load it. */
export const textEndsInEngine = (text: string | null | undefined): boolean => LEFT_OUT_BY_PI.test(text ?? "");

/** The text of an item says that a part of it was left out. */
export const textWasCut = (text: string | null | undefined): boolean => LEFT_OUT.test(text ?? "") || textEndsInEngine(text);
