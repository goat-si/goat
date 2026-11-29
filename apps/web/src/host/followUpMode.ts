// The input mode a composer sends a message with: the thread's own follow-up rule. Only a thread set to steer steers; a
// followup or collect thread (and one without a card yet) gets a follow-up. Every GOAT 2 composer path uses this: the
// thread composer, the bot composer, the side chat's /side question and Send to main thread.
import type { InputModeKnown, ThreadCard } from "./wire.ts";

export function followUpModeOf(card: Pick<ThreadCard, "followUpMode"> | null | undefined): InputModeKnown {
  return card?.followUpMode === "steer" ? "steer" : "followup";
}
