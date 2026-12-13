// The bot's Activity, sorted into what the person looks for (owner 2026-12-10): what needs them, what runs now, the Slack
// conversations the bot holds, and what is done. A Slack conversation is a bot thread the host opens for one Slack DM or
// channel thread (goat2-host-core slack_runtime/flow.rs: kind "bot", id "thr_slack_<hash>" or "thr_slack_unlinked_<hash>",
// parent the bot's session); it answers in Slack, so it lists under Slack and stays out of the bot's own Tasks.
import { botTaskBucket } from "../host/cardSelectors.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { BotWorkRow } from "@goat2/contracts-rs";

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
  /** Work running now, queued work the host's work ledger holds included (a Slack conversation counts under slack). */
  readonly running: number;
  /** Slack conversations still answering; one waiting on the person counts under needsYou. */
  readonly slack: number;
  readonly done: number;
}

/**
 * The ledger rows of work still in play: a row whose worker card here is archived is left out, so a worker the bot or
 * the person archived leaves the Tasks list even while a host still holds its row (#5893). Unarchived, its card lists it.
 * A row belongs to a card as the Tasks list matches them (same thread id; a remote card only on its machine): the store
 * keys a remote card by its machine-scoped key, never its bare id.
 */
export function liveBotWorkRows(
  rows: ReadonlyArray<BotWorkRow> | undefined,
  cards: Readonly<Record<string, Pick<ThreadCard, "id" | "machine" | "archivedAt">>>,
  localMachineName?: string | null,
): ReadonlyArray<BotWorkRow> | undefined {
  if (!rows || rows.length === 0) return rows;
  return filterArchivedLedgerRows(rows, Object.values(cards), localMachineName);
}

/** The ledger row for a card as the Tasks list matches it: same thread id, and for a remote card the same machine. */
function ledgerRowOf(card: ThreadCard, rows: ReadonlyArray<BotWorkRow>): BotWorkRow | undefined {
  return rows.find((row) => row.threadId === card.id && (card.machine ? row.machine === card.machine.name : true));
}

/** Hide archived local and same-machine remote twins, preserving queued and missing remote work. */
export function filterArchivedLedgerRows(
  rows: readonly BotWorkRow[],
  cards: readonly Pick<ThreadCard, "id" | "archivedAt" | "machine">[],
  localMachineName?: string | null,
): readonly BotWorkRow[] {
  const local = new Set<string>();
  const remote = new Map<string, Set<string>>();
  for (const card of cards) {
    if (!card.archivedAt) continue;
    if (!card.machine) local.add(card.id);
    else {
      const names = remote.get(card.id) ?? new Set<string>();
      names.add(card.machine.name);
      remote.set(card.id, names);
    }
  }
  const visible = rows.filter((row) => !row.threadId || !(
    (local.has(row.threadId) && (!row.machine || (localMachineName != null && row.machine === localMachineName))) ||
    (row.machine && remote.get(row.threadId)?.has(row.machine))
  ));
  return visible.length === rows.length ? rows : visible;
}

/**
 * The four Activity buckets, each piece of work in exactly one, read as the Tasks list reads it: a failed thread or one
 * the work ledger says waits for the person is Needs you; queued ledger work with no card yet is Running. The ledger
 * rows come only from a host that keeps the ledger.
 */
export function botActivityCounts(
  workers: readonly ThreadCard[],
  work?: ReadonlyArray<BotWorkRow>,
): BotActivityCounts {
  const rows = work ?? [];
  let needsYou = 0;
  let running = 0;
  let slack = 0;
  let done = 0;
  const matched = new Set<BotWorkRow>();
  for (const card of workers) {
    const row = ledgerRowOf(card, rows);
    if (row) matched.add(row);
    const listed = botTaskBucket(card);
    const bucket = listed === "running" && row?.state === "waiting_for_you" ? "needs_you" : listed;
    if (bucket === "needs_you" || bucket === "failed") needsYou++;
    else if (bucket === "done") done++;
    else if (isSlackConversation(card)) slack++;
    else running++;
  }
  for (const row of rows) {
    if (matched.has(row) || row.state === "done") continue;
    if (row.state === "waiting_for_you") needsYou++;
    else running++;
  }
  return { needsYou, running, slack, done };
}
