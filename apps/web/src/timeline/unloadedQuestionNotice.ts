import type { BotInputNotice } from "@goat2/client/bot-input-notice";

/** Outcomes that stay an answer in the bot chat when their request is not loaded. */
const TOLD_AS_ANSWER: ReadonlySet<string> = new Set(["answered", "decided", "accept", "acceptForSession", "acceptAlways"]);

/**
 * What the bot chat says of a question that is not loaded. The bot is told a declined question as an answer, and no line of the
 * question says how it ended. The host writes the outcome just before. When that is not loaded either, only its own word
 * "decline" is left. What the bot is told never names the kind, so an approval or a secret of the bot reads the same.
 */
export function unloadedQuestionNotice(notice: BotInputNotice, outcome: string | undefined): BotInputNotice {
  if (notice.kind !== "answer") return notice;
  return (outcome === undefined ? notice.summary !== "decline" || notice.note !== undefined : TOLD_AS_ANSWER.has(outcome)) ? notice : { kind: "closed" };
}
