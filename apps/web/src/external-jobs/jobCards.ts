// External jobs in the Threads sidebar: each active job becomes one launcher card, and the job's threads name it as their
// launcher, so the list's own fold, Priority ranking, virtual list and Projects view place them. Only the sidebar's projection
// sees these cards (threads/thread-mode/sidebarCards.tsx): no command, search on the host or other reader does.
import type { ProjectPageState } from "@goat2/client";
import type { ThreadCard } from "@goat2/contracts-rs";
import { LOCAL_HOST_ENVIRONMENT_ID, resolveLauncherOwnerNode, threadKey } from "../host/threadIdentity.ts";
import type { TopSections } from "../sidebar/topSections.ts";
import { jobCardId, type ExternalJob, type JobsState } from "./model.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
export interface JobCardsView {
  /** The store key of the open thread: it keeps its row. */
  readonly openThreadId: string | null;
  /** Search lists every thread, those of finished jobs too. */
  readonly searching: boolean;
  /** Threads in a section that the person made. */
  readonly sections: TopSections["sections"];
  /** What the host holds back under each launcher (launch_pages/3). */
  readonly held?: readonly ProjectPageState[];
}

export const EXTERNAL_JOB_KIND = "external_job";

/** The job a thread belongs to. Older hosts and other threads have none. */
export const jobIdOf = (card: ThreadCard): string | null => card.externalJobId ?? null;

const launcherCards = new WeakMap<ExternalJob, ThreadCard>();
function launcherCardOf(job: ExternalJob): ThreadCard {
  const known = launcherCards.get(job);
  if (known) return known;
  const status = job.counts.needsYou > 0 ? "needs_you" : job.counts.running > 0 ? "running" : "idle";
  const card = {
    id: jobCardId(job.id), kind: EXTERNAL_JOB_KIND, title: job.title, projectId: job.projectId, botId: null, parent: null,
    engine: { providerInstanceId: EXTERNAL_JOB_KIND, modelSelection: { instanceId: EXTERNAL_JOB_KIND, model: EXTERNAL_JOB_KIND }, runtimeMode: "full-access", cwd: "" },
    engineRef: null, status, needsYou: status === "needs_you" ? { kind: "question", summary: "" } : null, latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 }, followUpMode: "followup", archivedAt: null,
    createdAt: job.createdAt, updatedAt: job.updatedAt, epoch: "", appliedSeq: 0, cardSeq: 0,
    ...(job.repo ? { repositoryKey: job.repo } : {}),
  } as unknown as ThreadCard;
  launcherCards.set(job, card);
  return card;
}

/** One copy per card and job, so a card that did not change keeps the shell the list derived from it. */
const links = new WeakMap<ThreadCard, { readonly jobId: string; readonly card: ThreadCard }>();
function linked(card: ThreadCard, jobId: string): ThreadCard {
  const known = links.get(card);
  if (known?.jobId === jobId) return known.card;
  const copy: ThreadCard = {
    ...card,
    launchedBy: { kind: "launch", via: "thread_launch", threadId: jobCardId(jobId), environmentId: LOCAL_HOST_ENVIRONMENT_ID, environmentLabel: null, threadTitle: null },
  };
  links.set(card, { jobId, card: copy });
  return copy;
}

function launcherKeyOf(card: ThreadCard, cards: Cards): string | null {
  const launcher = card.launchedBy;
  if (!launcher) return null;
  const node = resolveLauncherOwnerNode(card, launcher, cards);
  const key = node === undefined ? null : threadKey(launcher.threadId, node === null ? null : { nodeId: node });
  return key !== null && cards[key] ? key : null;
}

/** At work or waiting for the person: such a thread is never hidden, also when the job list is a moment behind. */
const isLive = (card: ThreadCard) => card.activeRunId != null || card.needsYou !== null || card.status === "running" || card.status === "queued";

/** Finished work that is not settled does not fold under a settled launcher (threadLaunchState.ts staysFoldedUnderLauncher). */
const foldsUnder = (card: ThreadCard, launcher: ThreadCard | undefined): boolean => launcher?.settledOverride !== "settled" || card.launchedBy?.via === "delegate_task" || card.settledOverride === "settled" || isLive(card);

/** The listed thread that a card's row is under; null for a row of its own, one that a person pinned or moved out included. */
function ownerKeyOf(card: ThreadCard, cards: Cards): string | null {
  if (card.pinnedAt != null || card.organizedParentThreadId === null) return null;
  const id = card.organizedParentThreadId ?? card.parent?.threadId ?? card.sideChatOf;
  if (id) return threadKey(id, card.machine);
  const launcher = launcherKeyOf(card, cards);
  return launcher !== null && foldsUnder(card, cards[launcher]) ? launcher : null;
}

/** A row that a person or its owner already placed: a subagent, a side chat, a moved thread, or one a listed thread launched. */
const hasOwnPlace = (card: ThreadCard, cards: Cards): boolean =>
  card.parent !== null || card.sideChatOf !== undefined || card.organizedParentThreadId !== undefined || launcherKeyOf(card, cards) !== null;

function place(cards: Cards, jobs: JobsState, view: JobCardsView): Cards {
  const active = new Set(jobs.active.map((job) => job.id));
  const placed = new Set(view.sections.flatMap((section) => section.members));
  const stays = (key: string, card: ThreadCard) => key === view.openThreadId || card.pinnedAt != null || card.snoozedUntil != null || card.organizedParentThreadId !== undefined || placed.has(key) || isLive(card);
  const rows: Record<string, ThreadCard> = {};
  /** The host has named every active job, so any other has finished: "Past external jobs" holds its quiet threads. */
  const past = new Set<string>();
  for (const job of jobs.active) rows[jobCardId(job.id)] = launcherCardOf(job);
  for (const key in cards) {
    const card = cards[key];
    if (!card) continue;
    const jobId = jobIdOf(card);
    if (jobId !== null && active.has(jobId)) rows[key] = hasOwnPlace(card, cards) ? card : linked(card, jobId);
    else {
      rows[key] = card;
      if (jobId !== null && jobs.complete && !view.searching && !stays(key, card)) past.add(key);
    }
  }
  if (past.size > 0) for (const key of finishedFamilies(cards, past, stays, view.held ?? [])) delete rows[key];
  return rows;
}

/** The finished threads and what is under them, which would otherwise become rows of their own. A thread that stays keeps everything
 * above it. So does an unread one without a job, loaded or held by the host: no count of the job names it. */
function finishedFamilies(cards: Cards, past: ReadonlySet<string>, stays: (key: string, card: ThreadCard) => boolean, held: readonly ProjectPageState[]): Set<string> {
  const ownerOf = (key: string) => { const card = cards[key]; return card ? ownerKeyOf(card, cards) : null; };
  const under = new Map<string, boolean>();
  const isUnder = (key: string): boolean => {
    const path: string[] = [];
    let found = false;
    for (let at: string | null = key; at !== null; at = ownerOf(at)) {
      if (past.has(at)) { found = true; break; }
      const known = under.get(at);
      if (known !== undefined) { found = known; break; }
      // Ends a loop, and is replaced below.
      under.set(at, false);
      path.push(at);
    }
    for (const at of path) under.set(at, found);
    return found;
  };
  const hidden = new Set(past);
  const kept = new Set<string>();
  const keep = (key: string) => { for (let at: string | null = key; at !== null && !kept.has(at); at = ownerOf(at)) kept.add(at); };
  for (const key in cards) {
    const card = cards[key];
    if (!card || past.has(key) || !isUnder(key)) continue;
    if (!stays(key, card) && !(card.unread && jobIdOf(card) === null)) hidden.add(key);
    else keep(key);
  }
  for (const page of held) {
    const key = page.unreadCount && page.parentThreadId !== undefined ? threadKey(page.parentThreadId, page.nodeId === undefined ? null : { nodeId: page.nodeId }) : null;
    if (key !== null && cards[key]) keep(key);
  }
  for (const key of kept) hidden.delete(key);
  return hidden;
}

/** One per mounted list. The same inputs give the same map. */
export function createJobCards() {
  let last: { readonly cards: Cards; readonly jobs: JobsState; readonly view: JobCardsView; readonly rows: Cards } | null = null;
  return (cards: Cards, jobs: JobsState, view: JobCardsView): Cards => {
    if (!jobs.complete && jobs.active.length === 0) return cards;
    if (last?.cards === cards && last.jobs === jobs && last.view.openThreadId === view.openThreadId && last.view.searching === view.searching && last.view.sections === view.sections && last.view.held === view.held) return last.rows;
    const rows = place(cards, jobs, view);
    last = { cards, jobs, view, rows };
    return rows;
  };
}
