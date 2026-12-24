// The one place that knows the host's external job frames (external_jobs/1, crates/goat2-contracts external_job.rs). The types are
// written out here until the generated ones are in this branch; everything else in this folder uses model.ts.
import type { ArtifactRecord, ClientFrame, HostFrame, MachineRef, ThreadCard, ThreadCardPullRequest } from "@goat2/contracts-rs";
import { newId, type HostClient } from "../host/client.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import type { ExternalJob, JobArtifact, JobPullRequest, JobsState } from "./model.ts";

interface WireClient { readonly key: string; readonly label: string; readonly kind: string }
export interface WireJob {
  readonly jobId: string; readonly title: string; readonly originClient: WireClient;
  readonly projectId?: string; readonly repo?: string; readonly branch?: string; readonly createdAt: string; readonly updatedAt: string;
  readonly totalThreads: number; readonly runningThreads: number; readonly needsYouThreads: number; readonly doneThreads: number;
  readonly failedThreads: number; readonly unavailableThreads?: number; readonly unreadThreads: number;
}
export interface WireJobs { readonly active: ReadonlyArray<WireJob>; readonly activeTotal: number; readonly pastTotal: number; readonly changedJobIds: ReadonlyArray<string> }
interface WireDetail {
  readonly job: WireJob; readonly activeThreads: ReadonlyArray<ThreadCard>; readonly activeTruncated?: boolean;
  readonly completedThreads: ReadonlyArray<ThreadCard>; readonly completedNextCursor?: string;
  readonly pullRequests: ReadonlyArray<{ readonly threadId: string; readonly machine?: MachineRef; readonly pullRequest: ThreadCardPullRequest }>;
  readonly artifacts: ReadonlyArray<ArtifactRecord>;
}
interface WireAction { readonly jobId: string; readonly affected: number; readonly failed?: ReadonlyArray<{ readonly threadId: string; readonly machine?: MachineRef; readonly message: string }> }
interface WireValue {
  readonly externalJobList?: { readonly jobs: ReadonlyArray<WireJob>; readonly total: number; readonly nextCursor?: string };
  readonly externalJobDetail?: WireDetail;
  readonly externalJobAction?: WireAction;
}

export const jobOf = (job: WireJob): ExternalJob => ({
  id: job.jobId, title: job.title, client: { kind: job.originClient.kind, label: job.originClient.label },
  projectId: job.projectId ?? null, repo: job.repo ?? null, branch: job.branch ?? null,
  counts: {
    total: job.totalThreads, running: job.runningThreads, needsYou: job.needsYouThreads, done: job.doneThreads, failed: job.failedThreads,
    unavailable: job.unavailableThreads ?? 0, unread: job.unreadThreads,
  },
  createdAt: job.createdAt, updatedAt: job.updatedAt,
});

/** The frame holds at most 200 active jobs. With more, a job that is not in it may still be active, so nothing is called finished. */
export const jobsStateOf = (frame: WireJobs): JobsState => ({
  complete: frame.activeTotal <= frame.active.length, active: frame.active.map(jobOf), pastCount: frame.pastTotal,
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
export interface JobActionResult { readonly affected: number; readonly failed: number }

export type JobsClient = Pick<HostClient, "command" | "joinFeed">;

async function ask<K extends keyof WireValue>(client: Pick<JobsClient, "command">, frame: object, key: K, readOnly: boolean): Promise<JobAnswer<NonNullable<WireValue[K]>>> {
  const result = await client.command(frame as Parameters<JobsClient["command"]>[0], newId(), { readOnly });
  const value = (result.value as WireValue | undefined)?.[key];
  if (result.ok && value) return { ok: true, value: value as NonNullable<WireValue[K]> };
  return { ok: false, missing: result.error?.reason === "job_not_found", message: localizeHostError(result.error?.message ?? "The host did not answer.") };
}

const completedOf = (detail: WireDetail): CompletedPage => ({ job: jobOf(detail.job), threads: detail.completedThreads, next: detail.completedNextCursor ?? null });

export async function readPastJobs(client: Pick<JobsClient, "command">, cursor: string | null): Promise<JobAnswer<JobPage>> {
  const answer = await ask(client, { type: "external_job_list", state: "past", ...(cursor ? { cursor } : {}) }, "externalJobList", true);
  return answer.ok ? { ok: true, value: { jobs: answer.value.jobs.map(jobOf), next: answer.value.nextCursor ?? null } } : answer;
}

export async function readJob(client: Pick<JobsClient, "command">, jobId: string): Promise<JobAnswer<JobDetail>> {
  const answer = await ask(client, { type: "external_job_detail", jobId }, "externalJobDetail", true);
  if (!answer.ok) return answer;
  const detail = answer.value;
  return { ok: true, value: {
    ...completedOf(detail), active: detail.activeThreads, activeTruncated: detail.activeTruncated === true,
    pullRequests: detail.pullRequests.map(({ threadId, machine, pullRequest }) => ({ threadId, machine: machine ?? null, pullRequest })),
    // The host lists the artifacts of its own machine only, so none of them names another one.
    artifacts: detail.artifacts.map(({ artifactId, title }) => ({ artifactId, title, machine: null })),
  } };
}

/** The host leaves the other lists empty in this answer, so only the completed threads are read from it. */
export async function readCompleted(client: Pick<JobsClient, "command">, jobId: string, cursor: string): Promise<JobAnswer<CompletedPage>> {
  const answer = await ask(client, { type: "external_job_detail", jobId, completedCursor: cursor }, "externalJobDetail", true);
  return answer.ok ? { ok: true, value: completedOf(answer.value) } : answer;
}

export async function actOnJob(client: Pick<JobsClient, "command">, jobId: string, action: "mark_read" | "stop_running"): Promise<JobAnswer<JobActionResult>> {
  const answer = await ask(client, { type: "external_job_" + action, jobId }, "externalJobAction", false);
  return answer.ok ? { ok: true, value: { affected: answer.value.affected, failed: answer.value.failed?.length ?? 0 } } : answer;
}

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
    this.send({ type: "subscribe_external_jobs", subId: this.subId } as unknown as ClientFrame);
  }

  onClosed() { this.subId = null; }

  onFrame(frame: HostFrame): boolean {
    const incoming = frame as unknown as { readonly type: string; readonly subId?: string };
    if (this.subId === null || incoming.subId !== this.subId) return false;
    if (incoming.type === "external_jobs") {
      const jobs = frame as unknown as WireJobs;
      // After a reconnect anything may have changed: null asks every open view to read again.
      this.onJobs(jobsStateOf(jobs), this.first ? null : jobs.changedJobIds);
      this.first = false;
    } else if (incoming.type === "error") this.subId = null;
    return true;
  }
}
