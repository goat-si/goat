// Thread candidates of the "@" menu, kept between keystrokes. The client publishes a new card object for every change and
// a new card map for every publication, so both are kept by identity: a keystroke reads no card, and a publication reads
// only the cards it changed.
import { cardProjectLabel, type MachineRef, type ThreadCard } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import type { MentionUsageMetadata } from "./composerCatalogTypes.ts";
import { rankTopMentions, scoreMentions, SECONDARY_WEIGHT_PATH_OR_URL, type RankingCandidate } from "./mentionRanking.ts";
import { MENTION_PREFIX_CAP, topOfEachKind, type ParsedMentionQuery } from "./mentionSections.ts";

type Cards = Readonly<Record<string, ThreadCard>>;

/** What a thread's row shows, except its description: that is translated text, made for the rows that are shown. */
export interface ThreadMention {
  readonly itemType: "thread";
  readonly id: string;
  readonly threadId: string;
  readonly machine: MachineRef | null;
  readonly title: string;
  /** The project a local thread's row names. */
  readonly project: string | null;
}

interface ThreadEntry {
  readonly projectId: string | null | undefined;
  readonly cwd: string | null;
  readonly root: string | null | undefined;
  /** The candidate outside and inside the open thread's project; null for a thread "@" never lists. */
  readonly candidates: readonly [RankingCandidate<ThreadMention>, RankingCandidate<ThreadMention>] | null;
}

export interface ThreadMentionIndex {
  readonly candidates: ReadonlyArray<RankingCandidate<ThreadMention>>;
  readonly machineNames: ReadonlyMap<string, string>;
  readonly activeProjectId: string | null;
  readonly activeRawThreadId: string | null;
  readonly activeHost: string | undefined;
  /** Whether a card is held for the thread. */
  readonly holds: (host: string | undefined, threadId: string) => boolean;
}

interface CardsIndex {
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly index: ThreadMentionIndex;
}

type GetUsage = ((id: string) => MentionUsageMetadata | null | undefined) | undefined;

interface ShownThreads {
  readonly rawQuery: string;
  readonly getUsage: GetUsage;
  readonly now: number | undefined;
  readonly candidates: ReadonlyArray<RankingCandidate<ThreadMention>>;
}

const shownThreads = new WeakMap<ThreadMentionIndex, ShownThreads>();
const entries = new WeakMap<ThreadCard, ThreadEntry>();
const indexes = new WeakMap<Cards, CardsIndex>();
const NO_CARDS: Cards = {};

const heldKey = (host: string | undefined, id: string) => (host ? `${host}:${id}` : `local:${id}`);

function threadEntryOf(card: ThreadCard): ThreadEntry {
  let entry = entries.get(card);
  if (!entry) {
    const listed = card.kind !== "bot" && card.kind !== "worker" && card.parent == null && !card.archivedAt && !card.sideChatOf;
    entry = {
      projectId: card.projectId,
      cwd: listed ? effectiveThreadCwd(card) : null,
      root: card.workspace?.root,
      candidates: listed ? threadCandidates(card) : null,
    };
    entries.set(card, entry);
  }
  return entry;
}

function threadCandidates(card: ThreadCard): NonNullable<ThreadEntry["candidates"]> {
  const title = card.title?.trim() || card.id;
  const project = cardProjectLabel(card);
  const updatedMs = card.updatedAt ? Date.parse(card.updatedAt) : NaN;
  const id = card.machine ? `thread:${card.machine.nodeId}:${card.id}` : `thread:${card.id}`;
  const outside: RankingCandidate<ThreadMention> = {
    id,
    kind: "thread",
    primary: title,
    aliases: project ? [project] : undefined,
    secondary: [{ text: card.id, weight: SECONDARY_WEIGHT_PATH_OR_URL }],
    label: title,
    state: { threadInCurrentProject: false },
    usage: Number.isFinite(updatedMs) ? { lastUsedAt: updatedMs } : undefined,
    data: { itemType: "thread", id, threadId: card.id, machine: card.machine ?? null, title, project },
  };
  return [outside, { ...outside, state: { threadInCurrentProject: true } }];
}

/** The threads "@" offers from the thread `threadId` in `cwd`, and what the host's title matches are checked against. */
export function threadMentionIndex(cards: Cards | null | undefined, threadId: string | null, cwd: string | null): ThreadMentionIndex {
  const held = cards ?? NO_CARDS;
  const kept = indexes.get(held);
  if (kept && kept.threadId === threadId && kept.cwd === cwd) return kept.index;
  const index = buildIndex(held, threadId, cwd);
  indexes.set(held, { threadId, cwd, index });
  return index;
}

function buildIndex(cards: Cards, threadId: string | null, cwd: string | null): ThreadMentionIndex {
  const activeCard = threadId ? cards[threadId] : undefined;
  const activeParts = threadId ? threadKeyParts(threadId) : null;
  const activeRawThreadId = activeParts?.threadId ?? threadId;
  const activeHost = activeParts?.nodeId ?? activeCard?.machine?.nodeId;
  const activeProjectId = activeCard?.projectId ?? null;
  const candidates: RankingCandidate<ThreadMention>[] = [];
  const machineNames = new Map<string, string>();
  const heldKeys = new Set<string>();
  for (const card of Object.values(cards)) {
    const host = card.machine?.nodeId;
    heldKeys.add(heldKey(host, card.id));
    const machineName = card.machine?.name.trim();
    if (host !== undefined && machineName) machineNames.set(host, machineName);
    if (card.id === activeRawThreadId && host === activeHost) continue;
    const entry = threadEntryOf(card);
    if (!entry.candidates) continue;
    const inProject = Boolean(
      (activeProjectId && entry.projectId === activeProjectId) || (cwd && (entry.cwd === cwd || entry.root === cwd)),
    );
    candidates.push(entry.candidates[inProject ? 1 : 0]);
  }
  return { candidates, machineNames, activeProjectId, activeRawThreadId, activeHost, holds: (host, id) => heldKeys.has(heldKey(host, id)) };
}

/**
 * The threads that can make it into the list for this query, chosen by the list's own order: the other kinds never push one
 * back in. Kept for the last query, because the list is built again when the file and title searches answer.
 */
export function threadCandidatesFor(
  index: ThreadMentionIndex,
  query: ParsedMentionQuery,
  getUsage: GetUsage,
  now: number | undefined,
): ReadonlyArray<RankingCandidate<ThreadMention>> {
  const kept = shownThreads.get(index);
  if (kept && kept.rawQuery === query.rawQuery && kept.getUsage === getUsage && kept.now === now) return kept.candidates;
  const candidates = chooseThreads(index.candidates, query, getUsage, now);
  shownThreads.set(index, { rawQuery: query.rawQuery, getUsage, now, candidates });
  return candidates;
}

function chooseThreads(
  all: ReadonlyArray<RankingCandidate<ThreadMention>>,
  { prefix, query }: ParsedMentionQuery,
  getUsage: GetUsage,
  now: number | undefined,
): ReadonlyArray<RankingCandidate<ThreadMention>> {
  const options = { getUsage, now };
  if (prefix === "thread") return rankTopMentions(all, query, MENTION_PREFIX_CAP, options).map((mention) => mention.candidate);
  if (prefix !== null) return [];
  // A bare "@" lists a thread only under Recent, after it was picked there before.
  if (query.trim().length === 0) return all.filter((candidate) => getUsage?.(candidate.id));
  return topOfEachKind(scoreMentions(all, query, options)).map((mention) => mention.candidate);
}
