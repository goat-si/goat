// Where an open job joins the thread screen: its view is a chunk of its own, loaded when a job is opened.
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { HostClient } from "../host/client.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { findThreadCard, threadKey } from "../host/threadIdentity.ts";
import type { JobMissionControlProps } from "./JobMissionControl.tsx";
import { readJobThreads } from "./jobsStore.ts";

export const JobMissionControlSlot = deferredSurface<JobMissionControlProps>(
  () => import("./JobMissionControl.tsx").then((m) => m.JobMissionControl),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

/** The thread a pull request tab of the job's panel reads from: its folder, on its machine. */
export function jobPullRequestSource(client: HostClient, jobId: string, at: { readonly host?: string | undefined; readonly repository: string; readonly number: number }) {
  const found = readJobThreads(client, jobId).detail?.pullRequests.find(({ pullRequest: pr }) => pr.number === at.number && pr.host.toLowerCase() === (at.host ?? "github.com").toLowerCase() && pr.repository.toLowerCase() === at.repository.toLowerCase());
  if (!found) return null;
  const threadId = threadKey(found.threadId, found.machine);
  const card = findThreadCard(client.getSnapshot().state.cards, threadId);
  return { threadId, cwd: card ? effectiveThreadCwd(card) : null };
}
