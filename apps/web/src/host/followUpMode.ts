// The input mode a composer sends a message with: the thread's own follow-up rule. A steer thread steers, a collect
// thread collects (the host's InputMode::Collect), and a followup thread, one with a mode this client does not know, or
// one without a card yet gets a follow-up. Every GOAT 2 composer path uses this: the thread composer, the bot composer,
// the side chat's /side question and Send to main thread.
import type { InputModeKnown, ThreadCard } from "./wire.ts";

export function followUpModeOf(card: Pick<ThreadCard, "followUpMode"> | null | undefined): InputModeKnown {
  const mode = card?.followUpMode;
  return mode === "steer" ? "steer" : mode === "collect" ? "collect" : "followup";
}
