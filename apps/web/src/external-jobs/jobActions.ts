// What a person can do with a job, from its row, its row menu and its own view. One call per job: the host walks the threads.
import type { ContextMenuItem } from "@goat2/contracts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { shortcutActionToast } from "../surfaces.ts";
import "../i18n/groups/externalJobs.ts";
import { webT } from "../i18n/index.ts";
import { actOnJob } from "./jobContract.ts";
import type { JobsHost } from "./jobsStore.ts";
import type { ExternalJob } from "./model.ts";

/** ok: everything was done. message: what a person must know when it was not. */
export interface JobOutcome { readonly ok: boolean; readonly message: string | null }
const outcomeOf = (answer: Awaited<ReturnType<typeof actOnJob>>, partly: "externalJobs.read.partly" | "externalJobs.stop.partly"): JobOutcome =>
  !answer.ok ? { ok: false, message: answer.message }
    : answer.value.failed > 0 ? { ok: false, message: webT(partly, { count: answer.value.failed }) } : { ok: true, message: null };

export const readJobThreadsNow = async (client: JobsHost, jobId: string): Promise<JobOutcome> => outcomeOf(await actOnJob(client, jobId, "mark_read"), "externalJobs.read.partly");

/** Asks first. A person who says no gets no message. */
export async function stopJob(client: JobsHost, job: ExternalJob): Promise<JobOutcome> {
  const { running } = job.counts;
  const question = webT(running === 1 ? "externalJobs.stop.askOne" : "externalJobs.stop.ask", { count: running, title: job.title });
  if (running === 0 || !(await confirmWithDialogFallback(question, { variant: "destructive" }))) return { ok: false, message: null };
  return outcomeOf(await actOnJob(client, job.id, "stop_running"), "externalJobs.stop.partly");
}

/** From the sidebar, where the row has no place for a message. */
function announced(outcome: JobOutcome): boolean {
  if (outcome.message !== null) shortcutActionToast("error", outcome.message);
  return outcome.ok;
}
export const markJobRead = async (client: JobsHost, jobId: string): Promise<boolean> => announced(await readJobThreadsNow(client, jobId));

export async function openJobMenu(input: { readonly client: JobsHost; readonly job: ExternalJob; readonly position: { readonly x: number; readonly y: number }; readonly open: () => void }): Promise<void> {
  const { client, job } = input;
  const items: ContextMenuItem[] = [
    { id: "open", label: webT("externalJobs.open") },
    { id: "read", label: webT("externalJobs.markRead"), disabled: job.counts.unread === 0 },
    { id: "stop", label: webT("externalJobs.stop"), destructive: true, separatorBefore: true, disabled: job.counts.running === 0 },
  ];
  const picked = await showContextMenuFallback(items, input.position);
  if (picked === "open") input.open();
  else if (picked === "read") await markJobRead(client, job.id);
  else if (picked === "stop") announced(await stopJob(client, job));
}
