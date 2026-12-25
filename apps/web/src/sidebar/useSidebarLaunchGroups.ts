// The launch groups of the thread sidebar: which are open, how many children each lists, and what "+N more" asks for. A
// launcher's quiet threads come from the host's launch pages; an external job's from the job itself (external-jobs/).
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { jobsCode } from "../external-jobs/jobsCode.ts";
import { loadMoreThreads, useAllJobThreads, useJobs } from "../external-jobs/jobsStore.ts";
import { jobIdOfCard } from "../external-jobs/model.ts";
import type { HostClient } from "../host/client.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { useLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import type { SidebarPartitionResult } from "./sidebarPartitionCache.ts";

const keyOfCard = (cardId: string) => scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, cardId as never));

export function useSidebarLaunchGroups({ client, fold, launchSummaryByParentKey, activeKey, cardByKey, held }: {
  readonly client: HostClient | null;
  readonly fold: SidebarPartitionResult["fold"];
  readonly launchSummaryByParentKey: SidebarPartitionResult["launchSummaryByParentKey"];
  readonly activeKey: string | null;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  /** The threads the host holds back under a launcher (useLaunchRows). */
  readonly held: { readonly remaining: (key: string) => number; readonly loadMore: (key: string) => void };
}) {
  const jobs = useJobs(client);
  const jobThreads = useAllJobThreads(client);
  const summaries = jobsCode()?.withJobSummaries(launchSummaryByParentKey, fold.childrenByParentKey, jobs, keyOfCard) ?? launchSummaryByParentKey;
  const jobIdOfKey = (key: string) => jobIdOfCard(cardByKey.get(key)?.id ?? "");
  /** Threads of a group that are not here yet. A job says whether there is a next page, so a thread that has its own row never leaves one over. */
  const remaining = (key: string): number => {
    const jobId = jobIdOfKey(key);
    if (jobId !== null) {
      const at = jobThreads.get(jobId);
      return at && at.next !== null ? Math.max(1, (at.detail ? at.detail.job.counts.done + at.detail.job.counts.failed : 0) - at.completed.length) : 0;
    }
    return held.remaining(key);
  };
  const groups = useLaunchGroupShowMore<EnvironmentThreadShell>(fold, activeKey, summaries, (key) => {
    const jobId = jobIdOfKey(key);
    if (jobId === null) held.loadMore(key);
    else if (client && remaining(key) > 0) void loadMoreThreads(client, jobId);
  });
  return { groups, remaining, summaries, jobs };
}
