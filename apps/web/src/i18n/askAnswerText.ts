import { ASK_ANSWER_NOTE } from "@goat2/client";
import { webT, type WebLocale, type WebTranslationKey } from "./index.ts";

// The words of @goat2/client askAnswer(): what the person did with a request.
const ANSWER_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  ["Approved", "ux.runtime.askAnswer.approved"],
  ["Approved for this session", "ux.runtime.askAnswer.approvedForSession"],
  ["Always allowed", "ux.runtime.askAnswer.alwaysAllowed"],
  ["Declined", "ux.runtime.askAnswer.declined"],
  ["Dismissed", "ux.runtime.askAnswer.dismissed"],
  ["Resent", "ux.runtime.askAnswer.resent"],
  ["Dropped", "ux.runtime.askAnswer.dropped"],
  ["Answered", "ux.runtime.askAnswer.answered"],
  ["Closed", "ux.runtime.askAnswer.closed"],
  ["Expired", "handoff.status.expired"],
  ["Withdrawn", "handoff.status.withdrawn"],
  ["Question closed", "botChat.questionClosed"],
]);
const ANSWERED_WITH = "Answered: ";

/** An answer record in the interface language. The chosen option, the person's own words and a note stay as they are. */
export function localizeAskAnswer(answer: string, locale?: WebLocale): string {
  const at = answer.indexOf(ASK_ANSWER_NOTE);
  if (at >= 0) {
    const note = answer.slice(at + ASK_ANSWER_NOTE.length);
    return webT("ux.runtime.askAnswer.withNote", { answer: localizeAskAnswer(answer.slice(0, at), locale), note }, locale);
  }
  const key = ANSWER_KEYS.get(answer);
  if (key !== undefined) return webT(key, undefined, locale);
  if (answer.startsWith(ANSWERED_WITH)) return webT("ux.runtime.askAnswer.answeredWith", { answer: answer.slice(ANSWERED_WITH.length) }, locale);
  return answer;
}
