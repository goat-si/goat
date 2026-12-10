// The bot's Activity, sorted into what the person looks for (owner 2026-12-10): what needs them, what runs now, the Slack
// conversations the bot holds, and what is done. A Slack conversation is a bot thread the host opens for one Slack DM or
// channel thread (goat2-host-core slack_runtime/flow.rs: kind "bot", id "thr_slack_<hash>" or "thr_slack_unlinked_<hash>",
// parent the bot's session); it answers in Slack, so it lists under Slack and stays out of the bot's own Tasks.
import { botTaskBucket } from "../host/cardSelectors.ts";
import type { ThreadCard } from "../host/wire.ts";

const SLACK_THREAD_PREFIX = "thr_slack_";

/** A thread the host opened for a Slack conversation (by its host-assigned id), never a worker or a person's thread. */
export function isSlackConversation(card: Pick<ThreadCard, "id" | "kind">): boolean {
  return card.kind === "bot" && card.id.startsWith(SLACK_THREAD_PREFIX);
}

export interface BotActivitySplit {
  /** Workers and other threads the bot started, for the Tasks list. */
  readonly tasks: readonly ThreadCard[];
  /** Slack conversations, for the Slack & channels list. */
  readonly channels: readonly ThreadCard[];
}

export function splitBotActivity(workers: readonly ThreadCard[]): BotActivitySplit {
  const tasks: ThreadCard[] = [];
  const channels: ThreadCard[] = [];
  for (const card of workers) (isSlackConversation(card) ? channels : tasks).push(card);
  return { tasks, channels };
}

export interface BotActivityCounts {
  /** Waiting on the person: an ask, an approval, a secret, a failed start or run to look at. */
  readonly needsYou: number;
  /** Workers running now (Slack conversations count under slack). */
  readonly running: number;
  /** Slack conversations running or waiting on the person now. */
  readonly slack: number;
  readonly done: number;
}

/** The four Activity buckets. A failed thread counts under Needs you: someone has to look at it. */
export function botActivityCounts(workers: readonly ThreadCard[]): BotActivityCounts {
  let needsYou = 0;
  let running = 0;
  let slack = 0;
  let done = 0;
  for (const card of workers) {
    const bucket = botTaskBucket(card);
    if (bucket === "needs_you" || bucket === "failed") needsYou++;
    else if (bucket === "done") done++;
    if (isSlackConversation(card)) {
      if (bucket !== "done") slack++;
    } else if (bucket === "running") running++;
  }
  return { needsYou, running, slack, done };
}
