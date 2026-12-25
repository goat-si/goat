// The host's external job frames (external_jobs/1, crates/goat2-contracts external_job.rs): the feed is here and what a person's
// action asks for is in jobRequests.ts. Everything else in this folder uses model.ts.
import type { ClientFrame, ExternalJob as WireJob, ExternalJobActionFailure, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import type { ExternalJob, JobArtifact, JobPullRequest, JobsState } from "./model.ts";

export const jobOf = (job: WireJob): ExternalJob => ({
  id: job.jobId, title: job.title, client: { kind: job.originClient.kind, label: job.originClient.label },
  projectId: job.projectId ?? null, repo: job.repo ?? null, branch: job.branch ?? null,
  counts: {
    total: job.totalThreads, running: job.runningThreads, needsYou: job.needsYouThreads, done: job.doneThreads, failed: job.failedThreads,
    unavailable: job.unavailableThreads ?? 0, unread: job.unreadThreads,
  },
  archived: job.archivedAt !== undefined, createdAt: job.createdAt, updatedAt: job.updatedAt,
});

/** The frame holds at most 200 active jobs. With more, a job that is not in it may still be active, so nothing is called finished. */
export const jobsStateOf = (frame: Extract<HostFrame, { type: "external_jobs" }>): JobsState => ({
  complete: frame.activeTotal <= frame.active.length, active: frame.active.map(jobOf), pastCount: frame.pastTotal, archivedCount: frame.archivedTotal,
});

export interface JobFailure { readonly ok: false; readonly missing: boolean; readonly message: string }
export type JobAnswer<T> = { readonly ok: true; readonly value: T } | JobFailure;
export interface JobPage { readonly jobs: ReadonlyArray<ExternalJob>; readonly next: string | null }
export interface CompletedPage { readonly job: ExternalJob; readonly threads: ReadonlyArray<ThreadCard>; readonly next: string | null }
export interface JobDetail extends CompletedPage {
  readonly active: ReadonlyArray<ThreadCard>;
  readonly activeTruncated: boolean;
  readonly pullRequests: ReadonlyArray<JobPullRequest>;
  readonly artifacts: ReadonlyArray<JobArtifact>;
}
export interface JobActionResult { readonly affected: number; readonly failed: ReadonlyArray<ExternalJobActionFailure> }

/** subscribe_external_jobs: one subscription per window connection, sent once this connection's host has said that it serves jobs. */
export class JobFeed {
  private subId: string | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly onJobs: (state: JobsState, changed: ReadonlyArray<string> | null) => void;
  private first = true;

  constructor(send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string, onJobs: JobFeed["onJobs"]) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.onJobs = onJobs;
  }

  onOpen() { this.subId = null; }

  serve(serves: boolean) {
    if (!serves || this.subId !== null) return;
    this.subId = this.nextSubId("external-jobs");
    this.first = true;
    this.send({ type: "subscribe_external_jobs", subId: this.subId });
  }

  onClosed() { this.subId = null; }

  onFrame(frame: HostFrame): boolean {
    if (this.subId === null || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "external_jobs") {
      // After a reconnect anything may have changed: null asks every open view to read again.
      this.onJobs(jobsStateOf(frame), this.first ? null : frame.changedJobIds);
      this.first = false;
    } else if (frame.type === "error") this.subId = null;
    return true;
  }
}
