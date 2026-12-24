// The launch groups of the thread sidebar: which are open, how many children each lists, and what "+N more" asks for. A
// launcher's quiet threads come from the host's launch pages; an external job's from the job itself (external-jobs/).
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { withJobSummaries } from "../external-jobs/jobSummaries.ts";
import { loadMoreThreads, useAllJobThreads, useJobs } from "../external-jobs/jobsStore.ts";
import { jobIdOfCard } from "../external-jobs/model.ts";
import type { HostClient } from "../host/client.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { useLaunchGroupShowMore } from "./launchGroupShowMore.ts";
import type { SidebarPartitionResult } from "./sidebarPartitionCache.ts";

const keyOfCard = (cardId: string) => scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, cardId as never));

export function useSidebarLaunchGroups({ client, pager, launchPages, fold, launchSummaryByParentKey, activeKey, cardByKey }: {
  readonly client: HostClient | null;
  readonly pager: ProjectCardPager | undefined;
  readonly launchPages: readonly ProjectPageState[];
  readonly fold: SidebarPartitionResult["fold"];
  readonly launchSummaryByParentKey: SidebarPartitionResult["launchSummaryByParentKey"];
  readonly activeKey: string | null;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
}) {
  const jobs = useJobs(client);
  const jobThreads = useAllJobThreads(client);
  const summaries = withJobSummaries(launchSummaryByParentKey, fold.childrenByParentKey, jobs, keyOfCard);
  const jobIdOfKey = (key: string) => jobIdOfCard(cardByKey.get(key)?.id ?? "");
  /** Threads of a group that are not here yet. A job says whether there is a next page, so a thread that has its own row never leaves one over. */
  const remaining = (key: string): number => {
    const jobId = jobIdOfKey(key);
    if (jobId !== null) {
      const at = jobThreads.get(jobId);
      return at && at.next !== null ? Math.max(1, (at.detail ? at.detail.job.counts.done + at.detail.job.counts.failed : 0) - at.completed.length) : 0;
    }
    const card = cardByKey.get(key);
    return (card && launchPages.find((page) => page.parentThreadId === card.id && page.nodeId === card.machine?.nodeId)?.remaining) ?? 0;
  };
  const groups = useLaunchGroupShowMore<EnvironmentThreadShell>(fold, activeKey, summaries, (key) => {
    const jobId = jobIdOfKey(key);
    const card = cardByKey.get(key);
    if (remaining(key) === 0) return;
    if (jobId !== null) { if (client) void loadMoreThreads(client, jobId); }
    else if (card) void pager?.nextChildren(card.id, card.machine?.nodeId);
  });
  return { groups, remaining, summaries, jobs };
}
