// What the external job surfaces show (devlog 2026-12-24-external-job-dashboard-ui). The host's wire names stay in the contract
// adapter: everything else in this folder works on these types.
import type { MachineRef, ThreadCardPullRequest } from "@goat2/contracts-rs";
import { JOB_KEY_PREFIX } from "../ui-state/uiState.ts";

/** The outside agent that started a job. `kind` picks the icon; `label` is the name a person reads. */
export interface JobClient {
  readonly kind: string;
  readonly label: string;
}

export interface JobCounts {
  readonly total: number;
  /** A running thread that also waits for the person counts in both running and needsYou. */
  readonly running: number;
  readonly needsYou: number;
  readonly done: number;
  readonly failed: number;
  /** Threads on another machine whose state this host does not know now. */
  readonly unavailable: number;
  readonly unread: number;
}

export interface ExternalJob {
  readonly id: string;
  readonly title: string;
  readonly client: JobClient;
  /** The project on this host, when the job has one: it places the row in the Projects view. */
  readonly projectId: string | null;
  readonly repo: string | null;
  readonly branch: string | null;
  readonly counts: JobCounts;
  /** The person put it away. It says nothing about its threads, and a job that works is listed all the same. */
  readonly archived: boolean;
  readonly createdAt: string;
  readonly updatedAt: string;
}

/** The jobs of the connected host. `complete`: every active job is in the list, so any other job has finished. */
export interface JobsState {
  readonly complete: boolean;
  readonly active: ReadonlyArray<ExternalJob>;
  readonly pastCount: number;
  readonly archivedCount: number;
}

export interface JobPullRequest {
  /** The thread that produced it: the panel reads that thread's folder on its machine. */
  readonly threadId: string;
  readonly machine: MachineRef | null;
  readonly pullRequest: ThreadCardPullRequest;
}

export interface JobArtifact {
  readonly artifactId: string;
  readonly title: string;
  readonly machine: MachineRef | null;
}

export const NO_JOBS: JobsState = { complete: false, active: [], pastCount: 0, archivedCount: 0 };

/** Running threads that do not wait for the person. The host counts a thread that does both twice; every thread is in the total once. */
export function workingThreads({ total, running, needsYou, done, failed, unavailable }: JobCounts): number {
  const both = running + needsYou + done + failed + unavailable - total;
  return running - Math.max(0, Math.min(both, running, needsYou));
}

/** Nothing runs or waits: the job is in the past list, or in the archived one. */
export const hasFinished = ({ counts }: ExternalJob): boolean => counts.running === 0 && counts.needsYou === 0;

export const jobCardId = (jobId: string): string => JOB_KEY_PREFIX + jobId;
export const jobIdOfCard = (cardId: string): string | null => (cardId.startsWith(JOB_KEY_PREFIX) ? cardId.slice(JOB_KEY_PREFIX.length) : null);
