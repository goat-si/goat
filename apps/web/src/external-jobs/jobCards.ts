// External jobs in the Threads sidebar: each active job becomes one launcher card, and the job's threads name it as their
// launcher, so the list's own fold, Priority ranking, virtual list and Projects view place them. Only the sidebar's projection
// sees these cards (threads/thread-mode/sidebarCards.tsx): no command, search on the host or other reader does.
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
}

export const EXTERNAL_JOB_KIND = "external_job";

/** The job a thread belongs to (ThreadCard.externalJobId, contract of 2026-12-24). Older hosts and other threads have none. */
export const jobIdOf = (card: object): string | null => {
  const id = (card as { readonly externalJobId?: unknown }).externalJobId;
  return typeof id === "string" && id !== "" ? id : null;
};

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

function launcherIsListed(card: ThreadCard, cards: Cards): boolean {
  const launcher = card.launchedBy;
  if (!launcher) return false;
  const node = resolveLauncherOwnerNode(card, launcher, cards);
  return node !== undefined && cards[threadKey(launcher.threadId, node === null ? null : { nodeId: node })] !== undefined;
}

/** A row that a person or its owner already placed: a subagent, a side chat, a moved thread, or one a listed thread launched. */
const hasOwnPlace = (card: ThreadCard, cards: Cards): boolean =>
  card.parent !== null || card.sideChatOf !== undefined || card.organizedParentThreadId !== undefined || launcherIsListed(card, cards);

/** At work or waiting for the person: such a thread is never hidden, also when the job list is a moment behind. */
const isLive = (card: ThreadCard) => card.activeRunId != null || card.needsYou !== null || card.status === "running" || card.status === "queued";

function place(cards: Cards, jobs: JobsState, view: JobCardsView): Cards {
  const active = new Set(jobs.active.map((job) => job.id));
  const placed = new Set(view.sections.flatMap((section) => section.members));
  const rows: Record<string, ThreadCard> = {};
  for (const job of jobs.active) rows[jobCardId(job.id)] = launcherCardOf(job);
  for (const key in cards) {
    const card = cards[key];
    if (!card) continue;
    const jobId = jobIdOf(card);
    if (jobId !== null && active.has(jobId)) rows[key] = hasOwnPlace(card, cards) ? card : linked(card, jobId);
    // The host has named every active job, so this one has finished: "Past external jobs" holds its quiet threads.
    else if (jobId === null || !jobs.complete || view.searching || key === view.openThreadId || card.pinnedAt != null || card.snoozedUntil != null || card.organizedParentThreadId !== undefined || placed.has(key) || isLive(card)) rows[key] = card;
  }
  return rows;
}

/** One per mounted list. The same inputs give the same map. */
export function createJobCards() {
  let last: { readonly cards: Cards; readonly jobs: JobsState; readonly view: JobCardsView; readonly rows: Cards } | null = null;
  return (cards: Cards, jobs: JobsState, view: JobCardsView): Cards => {
    if (!jobs.complete && jobs.active.length === 0) return cards;
    if (last?.cards === cards && last.jobs === jobs && last.view.openThreadId === view.openThreadId && last.view.searching === view.searching && last.view.sections === view.sections) return last.rows;
    const rows = place(cards, jobs, view);
    last = { cards, jobs, view, rows };
    return rows;
  };
}
