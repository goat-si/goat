// What a person can do with a job, from its row, its row menu and its own view. One call per job: the host walks the threads.
import type { ContextMenuItem } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { shortcutActionToast } from "../surfaces.ts";
import "../i18n/groups/externalJobs.ts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import type { JobActionResult } from "./jobContract.ts";
import { actOnJob, type JobAction } from "./jobRequests.ts";
import type { JobsHost } from "./jobsStore.ts";
import { hasFinished, type ExternalJob } from "./model.ts";

/** ok: everything was done. message: what a person must know when it was not. failed: the threads it did not reach. */
export interface JobOutcome { readonly ok: boolean; readonly message: string | null; readonly failed: JobActionResult["failed"] }
const DONE: JobOutcome = { ok: true, message: null, failed: [] };
async function act(client: JobsHost, jobId: string, action: JobAction): Promise<JobOutcome> {
  const answer = await actOnJob(client, jobId, action);
  if (!answer.ok) return { ok: false, message: answer.message, failed: [] };
  const { failed } = answer.value;
  if (failed.length === 0) return DONE;
  return { ok: false, message: webT(action === "read" ? "externalJobs.read.partly" : "externalJobs.stop.partly", { count: failed.length }), failed };
}

export const readJobThreadsNow = (client: JobsHost, jobId: string): Promise<JobOutcome> => act(client, jobId, "read");
/** Puts a finished job away, or back with the past ones. Its threads stay as they are. */
export const archiveJob = (client: JobsHost, job: ExternalJob): Promise<JobOutcome> => act(client, job.id, job.archived ? "unarchive" : "archive");

/** Asks first. A person who says no gets no message. again: a stop that left threads out is repeated, also when none is known to run. */
export async function stopJob(client: JobsHost, job: ExternalJob, again = false): Promise<JobOutcome> {
  const { running } = job.counts;
  const question = webT(running === 1 ? "externalJobs.stop.askOne" : "externalJobs.stop.ask", { count: running, title: job.title });
  if (running === 0 ? !again : !(await confirmWithDialogFallback(question, { variant: "destructive" }))) return { ok: false, message: null, failed: [] };
  return act(client, job.id, "stop");
}

const UNSEEN = /^This host does not see the thread on [\s\S]+ now, so it was not stopped\./;
/** Why a thread was not reached. The host names the machine in the one for a machine that is away, and so does the place that shows it. */
export const reasonOf = (message: string): string => (UNSEEN.test(message) ? webT("externalJobs.unseen") : localizeHostError(message));
/** A host that never met the machine sends its id as the name. */
export const machineNameOf = (machine: MachineRef | undefined): string | null =>
  machine === undefined ? null : machine.name === machine.nodeId ? webT("externalJobs.otherMachine") : machine.name;

/** From the sidebar, where the row has no place for a message. */
function announced(outcome: JobOutcome): boolean {
  const reasons = new Set(outcome.failed.map(({ machine, message }) => [machine && machine.name !== machine.nodeId ? machine.name : null, reasonOf(message)].filter(Boolean).join(": ")));
  if (outcome.message !== null) shortcutActionToast("error", [outcome.message, ...[...reasons].slice(0, 3)].join(" "));
  return outcome.ok;
}
export const markJobRead = async (client: JobsHost, jobId: string): Promise<boolean> => announced(await readJobThreadsNow(client, jobId));

export async function openJobMenu(input: { readonly client: JobsHost; readonly job: ExternalJob; readonly position: { readonly x: number; readonly y: number }; readonly open: () => void }): Promise<void> {
  const { client, job } = input;
  const items: ContextMenuItem[] = [
    { id: "open", label: webT("externalJobs.open") },
    { id: "read", label: webT("externalJobs.markRead"), disabled: job.counts.unread === 0 },
    { id: "stop", label: webT("externalJobs.stop"), destructive: true, separatorBefore: true, disabled: job.counts.running === 0 },
    ...(hasFinished(job) ? [{ id: "archive", label: webT(job.archived ? "externalJobs.unarchive" : "externalJobs.archive") }] : []),
  ];
  const picked = await showContextMenuFallback(items, input.position);
  if (picked === "open") input.open();
  else if (picked === "read") await markJobRead(client, job.id);
  else if (picked === "stop") announced(await stopJob(client, job));
  else if (picked === "archive") announced(await archiveJob(client, job));
}
