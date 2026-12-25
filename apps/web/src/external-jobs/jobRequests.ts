// What the host is asked about jobs when a person opens or changes something. Part of the chunk that jobsCode.ts loads.
import type { ClientFrame, CommandValue, ExternalJobDetail as WireDetail } from "@goat2/contracts-rs";
import { awaitHostAnswer } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { jobOf, type CompletedPage, type JobActionResult, type JobAnswer, type JobDetail, type JobPage } from "./jobContract.ts";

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
