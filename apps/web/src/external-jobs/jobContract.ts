// The one place that knows the host's external job frames (external_jobs/1, crates/goat2-contracts external_job.rs); everything else
// in this folder uses model.ts.
import type { ClientFrame, CommandValue, ExternalJob as WireJob, ExternalJobActionFailure, ExternalJobDetail as WireDetail, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { awaitHostAnswer } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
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

export type JobsClient = Pick<HostClient, "command" | "answerPort" | "commandTimeoutMs" | "joinFeed">;
type JobReader = Pick<JobsClient, "answerPort" | "commandTimeoutMs">;
type ReadBody<F> = F extends unknown ? Omit<F, "reqId"> : never;

/** The host refuses a job read that carries a clientRequestId, so it is no command. */
const readHost = (client: JobReader, body: ReadBody<Extract<ClientFrame, { type: "external_job_list" | "external_job_detail" }>>): Promise<CommandResult> =>
  awaitHostAnswer(client.answerPort, { frame: (reqId) => ({ ...body, reqId }), timeoutMs: client.commandTimeoutMs });

function answerOf<K extends "externalJobList" | "externalJobDetail" | "externalJobAction">(result: CommandResult, key: K): JobAnswer<NonNullable<CommandValue[K]>> {
  const value = result.value?.[key];
  if (result.ok && value) return { ok: true, value };
  return { ok: false, missing: result.error?.reason === "job_not_found", message: localizeHostError(result.error?.message ?? "The host did not answer.") };
}

const completedOf = (detail: WireDetail): CompletedPage => ({ job: jobOf(detail.job), threads: detail.completedThreads, next: detail.completedNextCursor ?? null });

export async function readJobList(client: JobReader, state: "past" | "archived", cursor: string | null): Promise<JobAnswer<JobPage>> {
  const answer = answerOf(await readHost(client, { type: "external_job_list", state, ...(cursor ? { cursor } : {}) }), "externalJobList");
  return answer.ok ? { ok: true, value: { jobs: answer.value.jobs.map(jobOf), next: answer.value.nextCursor ?? null } } : answer;
}

export async function readJob(client: JobReader, jobId: string): Promise<JobAnswer<JobDetail>> {
  const answer = answerOf(await readHost(client, { type: "external_job_detail", jobId }), "externalJobDetail");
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
export async function readCompleted(client: JobReader, jobId: string, cursor: string): Promise<JobAnswer<CompletedPage>> {
  const answer = answerOf(await readHost(client, { type: "external_job_detail", jobId, completedCursor: cursor }), "externalJobDetail");
  return answer.ok ? { ok: true, value: completedOf(answer.value) } : answer;
}

export type JobAction = "read" | "stop" | "archive" | "unarchive";
const actionFrame = (jobId: string, action: JobAction) =>
  action === "read" ? { type: "external_job_mark_read", jobId } as const
    : action === "stop" ? { type: "external_job_stop_running", jobId } as const
      : { type: "external_job_archive", jobId, archived: action === "archive" } as const;

export async function actOnJob(client: Pick<JobsClient, "command">, jobId: string, action: JobAction): Promise<JobAnswer<JobActionResult>> {
  const answer = answerOf(await client.command(actionFrame(jobId, action)), "externalJobAction");
  return answer.ok ? { ok: true, value: { affected: answer.value.affected, failed: answer.value.failed ?? [] } } : answer;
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
