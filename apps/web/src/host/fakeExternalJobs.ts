// Demo external jobs (?fake=<scene>&demo=external-jobs and the tests), served as goat2-host does (external_jobs/1): the counts come
// from the threads themselves, and a job's finished threads stay out of the card stream until the client asks for them by id.
// seen keeps every job and lookup frame, so a test can prove what was asked and what never was.
import type { ArtifactRecord, ClientFrame, ExternalJob, ExternalJobPullRequest, HostFrame, MachineRef, ProjectCardPage, ThreadCard, ThreadCardPullRequest } from "@goat2/contracts-rs";
import type { FakeThread, FakeWorld } from "./fake-host/types.ts";
import { blankCard, item, line } from "./fake-host/helpers.ts";

const PAGE = 25;
const STUDIO: MachineRef = { nodeId: "studio-node", name: "Mac Studio" };

export interface FakeJob {
  readonly id: string;
  readonly title: string;
  readonly client: { readonly key: string; readonly label: string; readonly kind: string };
  readonly branch?: string;
  readonly pullRequests?: ReadonlyArray<ExternalJobPullRequest>;
  readonly artifacts?: ReadonlyArray<Pick<ArtifactRecord, "artifactId" | "title">>;
  readonly projectId?: string;
}
export interface FakeJobsPort {
  readonly world: FakeWorld;
  readonly emit: (frame: HostFrame) => void;
  readonly onFrame: (listener: (frame: HostFrame) => void) => unknown;
  readonly stop: (thread: FakeThread) => void;
  readonly read: (thread: FakeThread) => void;
}
type Seen = { readonly type: string; readonly jobId?: string; readonly completedCursor?: string; readonly state?: string; readonly archived?: boolean; readonly clientRequestId?: string; readonly cursor?: string; readonly projectPage?: { readonly kind: string; readonly parentThreadId?: string; readonly foldExternalJobs?: boolean; readonly foldDescendants?: boolean; readonly query?: string; readonly threadIds?: readonly string[] } };
type Incoming = Seen & { readonly subId?: string; readonly reqId?: string };

export const jobOfCard = (card: ThreadCard) => card.externalJobId;
/** A job as the host sends it. */
export const wireJob = (jobId: string, more: Partial<ExternalJob> = {}): ExternalJob => {
  const job = {
    jobId, jobKey: jobId, grouping: "explicit", title: jobId, originClient: { key: "k", label: "Claude Code", kind: "claude_code", transport: "mcp" }, createdAt: "", updatedAt: "",
    totalThreads: 0, runningThreads: 0, needsYouThreads: 0, doneThreads: 0, failedThreads: 0, unreadThreads: 0, prCount: 0, artifactCount: 0, ...more,
  };
  return { ...job, active: job.runningThreads > 0 || job.needsYouThreads > 0 };
};
/** The host reads these frames with no field more: a read has no clientRequestId, and a write needs one. */
const READS = ["external_job_list", "external_job_detail"];
const asks = (card: ThreadCard) => card.needsYou !== null;
const runs = (card: ThreadCard) => card.activeRunId != null;
const active = (card: ThreadCard) => asks(card) || runs(card);

export class FakeExternalJobs {
  readonly seen: Seen[] = [];
  /** Threads that a Stop does not reach, as on a machine that went offline. */
  readonly unreachable = new Set<string>();
  /** A job's threads on machines this host does not see now: it holds no card of them. */
  readonly away = new Map<string, ReadonlyArray<{ readonly threadId: string; readonly machine: MachineRef }>>();
  private readonly archived = new Set<string>();
  private readonly subs = new Set<string>();
  private readonly changed = new Set<string>();
  /** Card reads: their answers are no change of a job. */
  private readonly reads = new Set<string>();
  readonly jobs: ReadonlyArray<FakeJob>;
  private readonly port: FakeJobsPort;

  constructor(port: FakeJobsPort, jobs: ReadonlyArray<FakeJob>) {
    this.port = port;
    this.jobs = jobs;
    port.onFrame((frame) => {
      const jobId = frame.type === "card_changed" && !this.reads.has(frame.subId) ? jobOfCard(frame.card) : undefined;
      if (jobId === undefined) return;
      if (this.changed.size === 0) queueMicrotask(() => { const changed = [...this.changed]; this.changed.clear(); for (const subId of this.subs) this.emitJobs(subId, changed); });
      this.changed.add(jobId);
    });
  }

  private threads(jobId: string) {
    return Object.values(this.port.world.threads).filter((thread) => jobOfCard(thread.card) === jobId).sort((a, b) => b.card.updatedAt.localeCompare(a.card.updatedAt));
  }

  private wire(job: FakeJob): ExternalJob {
    const cards = this.threads(job.id).map((thread) => thread.card);
    const count = (test: (card: ThreadCard) => boolean) => cards.filter(test).length;
    const away = this.away.get(job.id)?.length ?? 0;
    return wireJob(job.id, {
      title: job.title, originClient: { ...job.client, transport: "mcp" }, ...(this.archived.has(job.id) ? { archivedAt: "2026-12-24T09:00:00.000Z" } : {}), repo: "github.com/goat-si/goat", ...(job.projectId ? { projectId: job.projectId } : {}), ...(job.branch ? { branch: job.branch } : {}),
      createdAt: cards.at(-1)?.updatedAt ?? "", updatedAt: cards[0]?.updatedAt ?? "", totalThreads: cards.length + away, ...(away > 0 ? { unavailableThreads: away } : {}),
      runningThreads: count(runs), needsYouThreads: count(asks), doneThreads: count((card) => !active(card) && card.status !== "failed"),
      failedThreads: count((card) => card.status === "failed"), unreadThreads: count((card) => card.unread === true),
      prCount: job.pullRequests?.length ?? 0, artifactCount: job.artifacts?.length ?? 0,
    });
  }

  private finished(state: string | undefined) { return this.jobs.filter((job) => !this.isActive(job) && this.archived.has(job.id) === (state === "archived")); }

  private isActive(job: FakeJob) { return this.threads(job.id).some(({ card }) => active(card)); }

  private emitJobs(subId: string, changedJobIds: string[]) {
    const open = this.jobs.filter((job) => this.isActive(job)).map((job) => this.wire(job));
    this.port.emit({ type: "external_jobs", subId, active: open, activeTotal: open.length, pastTotal: this.finished("past").length, archivedTotal: this.finished("archived").length, changedJobIds });
  }

  /** The host folds a job's quiet threads, and the quiet threads that another thread launched, out of a subscription that asks for it. */
  hides(card: ThreadCard, page: object | undefined) {
    const { foldExternalJobs, foldDescendants } = (page ?? {}) as NonNullable<Seen["projectPage"]>;
    return !active(card) && ((foldExternalJobs === true && jobOfCard(card) !== undefined) || (foldDescendants === true && card.launchedBy != null));
  }

  private heldUnder(threadId: string) { return Object.values(this.port.world.threads).map((thread) => thread.card).filter((card) => card.launchedBy?.threadId === threadId && !active(card)); }

  /** One page for each launcher whose threads that subscription holds back. */
  heldPages(page: object | undefined): ProjectCardPage[] {
    if ((page as Seen["projectPage"])?.foldDescendants !== true) return [];
    return Object.values(this.port.world.threads).flatMap(({ card }) => {
      const { length } = this.heldUnder(card.id);
      return length > 0 && jobOfCard(card) !== undefined ? [{ projectId: null, parentThreadId: card.id, before: "held-0", totalCount: length, remaining: length }] : [];
    });
  }

  /** Whether the frame was about external jobs, and answered. */
  take(sent: ClientFrame): boolean {
    const frame = sent as unknown as Incoming;
    const { subId, reqId } = frame;
    if (subId !== undefined) {
      if (frame.type === "subscribe_external_jobs") {
        this.seen.push(frame);
        this.subs.add(subId);
        this.emitJobs(subId, []);
        return true;
      }
      if (frame.type === "unsubscribe") return this.subs.delete(subId);
      if (frame.type !== "subscribe_cards" || !["lookup", "search", "children"].includes(frame.projectPage?.kind ?? "")) return false;
      this.seen.push(frame);
      const parent = frame.projectPage?.parentThreadId;
      if (parent !== undefined) {
        const held = this.heldUnder(parent);
        this.reads.add(subId);
        for (const card of held) this.port.emit({ type: "card_changed", subId, card });
        this.port.emit({ type: "card_page", subId, pages: [{ projectId: null, parentThreadId: parent, before: null, totalCount: held.length, remaining: 0 }] });
        return true;
      }
      const { threadIds = [], query } = frame.projectPage ?? {};
      const found = query === undefined ? threadIds.map((id) => this.port.world.threads[id]?.card)
        : Object.values(this.port.world.threads).map((thread) => thread.card).filter((card) => card.title.toLowerCase().includes(query.toLowerCase()));
      this.reads.add(subId);
      for (const card of found) {
        if (card) this.port.emit({ type: "card_changed", subId, card });
      }
      this.port.emit({ type: "card_page", subId, pages: [] } as unknown as HostFrame);
      return true;
    }
    if (reqId === undefined || !frame.type.startsWith("external_job_")) return false;
    this.seen.push(frame);
    if (READS.includes(frame.type) === (frame.clientRequestId !== undefined)) {
      this.port.emit({ type: "error", reqId, code: "bad_frame", message: "unknown or missing field clientRequestId" } as unknown as HostFrame);
      return true;
    }
    const answer = (value: object) => this.port.emit({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame);
    if (frame.type === "external_job_list") {
      const found = this.finished(frame.state);
      const from = Number(frame.cursor ?? 0);
      answer({ externalJobList: { jobs: found.slice(from, from + PAGE).map((job) => this.wire(job)), total: found.length, ...(found.length > from + PAGE ? { nextCursor: String(from + PAGE) } : {}) } });
      return true;
    }
    const job = this.jobs.find((entry) => entry.id === frame.jobId);
    if (!job) {
      this.port.emit({ type: "command_result", reqId, ok: false, error: { code: "not_found", reason: "job_not_found", message: "No such job.", retryable: false } } as unknown as HostFrame);
      return true;
    }
    const threads = this.threads(job.id);
    if (frame.type === "external_job_detail") {
      const done = threads.filter(({ card }) => !active(card)).map((thread) => thread.card);
      const from = Number(frame.completedCursor ?? 0);
      const first = frame.completedCursor === undefined;
      answer({ externalJobDetail: {
        job: this.wire(job), activeThreads: first ? threads.filter(({ card }) => active(card)).map((thread) => thread.card) : [], completedThreads: done.slice(from, from + PAGE),
        ...(done.length > from + PAGE ? { completedNextCursor: String(from + PAGE) } : {}), pullRequests: first ? job.pullRequests ?? [] : [], artifacts: first ? job.artifacts ?? [] : [],
      } });
      return true;
    }
    if (frame.type === "external_job_archive") {
      const changed = this.archived.has(job.id) !== frame.archived;
      if (frame.archived) this.archived.add(job.id);
      else this.archived.delete(job.id);
      answer({ externalJobAction: { jobId: job.id, affected: changed ? 1 : 0 } });
      for (const subId of this.subs) this.emitJobs(subId, [job.id]);
      return true;
    }
    const stopping = frame.type === "external_job_stop_running";
    const targets = threads.filter(({ card }) => (stopping ? runs(card) : card.unread === true));
    const failed = targets.filter(({ card }) => this.unreachable.has(card.id));
    for (const thread of targets) if (!failed.includes(thread)) (stopping ? this.port.stop : this.port.read)(thread);
    answer({ externalJobAction: { jobId: job.id, affected: targets.length - failed.length, failed: [
      ...failed.map(({ card }) => ({ threadId: card.id, ...(card.machine ? { machine: card.machine } : {}), message: "The computer did not answer." })),
      ...(stopping ? this.away.get(job.id) ?? [] : []).map(({ threadId, machine }) => ({ threadId, machine, message: "This host does not see the thread on " + machine.name + " now, so it was not stopped. Try again when that machine is connected." })),
    ] } });
    return true;
  }
}

const DONE = ["List every caller of the old billing API", "Read the new API's limits", "Map old invoice fields to new ones", "Port the invoice list", "Port refunds", "Write the migration script", "Check rounding in old invoices", "Update the billing docs", "Add retry to webhook delivery", "Remove the old client"];

/** Adds the demo jobs' threads to the world: one active job, one that only waits, and two that finished. */
export function withExternalJobs(world: FakeWorld, now: Date): ReadonlyArray<FakeJob> {
  const minutesAgo = (minutes: number) => new Date(now.getTime() - minutes * 60_000).toISOString();
  const add = (jobId: string | undefined, id: string, title: string, minutes: number, more: Partial<ThreadCard>, lines: FakeThread["lines"] = []) => {
    const at = minutesAgo(minutes);
    const base = blankCard(id, "user", title, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/Users/jun/code/goat", projectId: "goat" });
    const card = { ...base, latestAnswerExcerpt: "Done. The tests pass.", appliedSeq: lines.length + 1, ...more, ...(jobId === undefined ? {} : { externalJobId: jobId }) } as ThreadCard;
    world.threads[id] = { card, lines: [line(1, at, { type: "thread.created", kind: card.kind, title, projectId: card.projectId, botId: null, parent: null, engine: card.engine, followUpMode: card.followUpMode }), ...lines] };
  };
  const running = (runId: string, minutes: number, excerpt: string, machine?: MachineRef): Partial<ThreadCard> =>
    ({ status: "running", activeRunId: runId, activeRunStartedAt: minutesAgo(minutes), latestAnswerExcerpt: excerpt, ...(machine ? { machine } : {}) });
  const start = (runId: string, minutes: number) => line(2, minutesAgo(minutes), { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null });

  add("job-billing", "xj-search", "Move the search filters to the new API", 2, running("run-xj-1", 9, "Running the filter tests against the new API."), [start("run-xj-1", 9)]);
  add("job-billing", "xj-export", "Port the CSV export", 4, running("run-xj-2", 6, "Reading how the export pages its rows.", STUDIO), [start("run-xj-2", 6)]);
  add("job-billing", "xj-currency", "Convert old invoices", 1, { status: "needs_you", activeRunId: "run-xj-3", needsYou: { kind: "question", summary: "Which currency should old invoices use?" }, latestAnswerExcerpt: "" }, [
    start("run-xj-3", 5),
    line(3, minutesAgo(1), { type: "item.completed", runId: "run-xj-3", engineLocator: null, item: { ...item("xj-currency", "run-xj-3", "it-xj-3", minutesAgo(1), { type: "user_input_request", requestId: "req-xj-3", questions: [
      { id: "currency", header: "Currency", question: "Which currency should old invoices use?", required: true, options: [{ label: "The customer's own", description: "Reads it from the account" }, { label: "US dollars", description: "Converts at the invoice date" }] },
    ] }), status: "waiting" } }),
    line(4, minutesAgo(1), { type: "request.opened", requestId: "req-xj-3", runId: "run-xj-3", itemId: "it-xj-3", kind: "question", summary: "Which currency should old invoices use?" }),
  ]);
  // What one of the job's threads launched: the host holds these back too (launch_pages/3).
  const launchedBy = { kind: "launch", via: "thread_launch", threadId: "xj-search", environmentId: null, environmentLabel: null, threadTitle: null } as const;
  for (const [i, title] of ["Try the filters on old data", "Compare the sort order"].entries()) add(undefined, "held-" + i, title, 7 + i, { launchedBy });
  for (let i = 0; i < 30; i++) {
    const title = (DONE[i % DONE.length] ?? "") + (i < DONE.length ? "" : " (" + (Math.floor(i / DONE.length) + 1) + ")");
    add("job-billing", "xj-done-" + i, title, 15 + i * 7, { ...(i < 2 ? { unread: true } : {}), ...(i === 1 ? { machine: STUDIO } : {}) });
  }
  add("job-docs", "xj-docs", "Check every link in the docs", 12, running("run-xj-9", 12, "412 of 900 links checked."), [start("run-xj-9", 12)]);
  for (const [i, title] of ["Compare the two parsers", "Pick one and write down why"].entries()) add("job-parser", "xj-parser-" + i, title, 1500 + i, {});
  add("job-flags", "xj-flags", "Remove the old feature flags", 2900, {});
  const pullRequest = (number: number, title: string): ThreadCardPullRequest =>
    ({ host: "github.com", repository: "goat-si/goat", number, url: "https://github.com/goat-si/goat/pull/" + number, state: "open", title, headBranch: "billing-api", baseBranch: "main", isDraft: false });
  const claude = { key: "claude-code", label: "Claude Code", kind: "claude_code" };
  return [
    { id: "job-billing", title: "Move billing to the new API", client: claude, projectId: "goat", branch: "billing-api",
      pullRequests: [{ threadId: "xj-done-3", pullRequest: pullRequest(7712, "Port the invoice list") }, { threadId: "xj-done-1", machine: STUDIO, pullRequest: pullRequest(7709, "Read the new API's limits") }],
      artifacts: [{ artifactId: "xj-plan" as ArtifactRecord["artifactId"], title: "Billing move plan" }] },
    { id: "job-docs", title: "Check the docs for dead links", client: { key: "codex", label: "Codex", kind: "codex" }, projectId: "goat" },
    { id: "job-parser", title: "Choose a parser", client: claude, projectId: "goat" },
    { id: "job-flags", title: "Clean up old feature flags", client: { key: "my-script", label: "nightly-script", kind: "other" } },
  ];
}
