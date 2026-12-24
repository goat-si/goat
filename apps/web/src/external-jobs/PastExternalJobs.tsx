// "Past external jobs · N": one closed line under the thread list, and in it the archived ones under a line of their own. Opening a
// line reads one page of jobs and none of their threads.
import { useState } from "react";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { ROW_ACTIVE, ROW_FRAME, ROW_IDLE, ROW_SLIM, ROW_SLIM_RADIUS } from "../sidebar/sidebarRowFrame.ts";
import "../i18n/groups/externalJobs.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils.ts";
import type { openJobMenu } from "./jobActions.ts";
import { JobClientIcon } from "./JobClientIcon.tsx";
import { loadJobList, useJobList, useJobs, type JobListKind, type JobsHost } from "./jobsStore.ts";

const LINE = "flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-(--radius-control) px-2 text-left font-medium text-sidebar-muted-foreground text-xs outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:cursor-default";

/** The menu loads when it is first asked for. */
const showJobMenu = async (input: Parameters<typeof openJobMenu>[0]) => (await import("./jobActions.ts")).openJobMenu(input);

interface Props { readonly client: JobsHost | null; readonly openJobId: string | null; readonly onOpenJob: (jobId: string) => void }

export function PastExternalJobs(props: Props) {
  const { client } = props;
  const { pastCount, archivedCount } = useJobs(client);
  const [pastOpen, setPastOpen] = useState(false);
  const [archivedOpen, setArchivedOpen] = useState(false);
  if (!client || pastCount + archivedCount === 0) return null;
  return (
    <div data-past-external-jobs="" className="mx-0.5 flex max-h-72 min-h-0 shrink-0 flex-col overflow-y-auto px-1 pb-1">
      {pastCount > 0 ? <Fold {...props} key="past" client={client} kind="past" count={pastCount} open={pastOpen} onOpenChange={setPastOpen} /> : null}
      {archivedCount > 0 && (pastOpen || pastCount === 0) ? <Fold {...props} key="archived" nested={pastCount > 0} client={client} kind="archived" count={archivedCount} open={archivedOpen} onOpenChange={setArchivedOpen} /> : null}
    </div>
  );
}

function Fold({ client, openJobId, onOpenJob, kind, count, open, nested = false, onOpenChange }: Props & { readonly nested?: boolean; readonly client: JobsHost; readonly kind: JobListKind; readonly count: number; readonly open: boolean; readonly onOpenChange: (open: boolean) => void }) {
  const t = useWebT();
  const pages = useJobList(client, kind, open);
  const Chevron = open ? ChevronDownIcon : ChevronRightIcon;
  const label = t(kind === "past" ? "externalJobs.past" : "externalJobs.archived", { count });
  return (
    <section aria-label={label} className={cn("flex shrink-0 flex-col", nested && "pl-3")}>
      <button type="button" data-external-jobs-toggle={kind} aria-expanded={open} onClick={() => onOpenChange(!open)} className={LINE}>
        <Chevron aria-hidden className="size-3.5 shrink-0 opacity-75" /><span className="truncate tabular-nums">{label}</span>
      </button>
      {open ? (
        <ul aria-busy={pages.loading} className="flex flex-col gap-px">
          {pages.jobs.map((job) => (
            <li key={job.id} className="list-none">
              <button type="button" data-past-external-job={job.id} aria-current={openJobId === job.id ? "page" : undefined} onClick={() => onOpenJob(job.id)}
                onContextMenu={(event) => {
                  event.preventDefault();
                  void showJobMenu({ client, job, position: { x: event.clientX, y: event.clientY }, open: () => onOpenJob(job.id) });
                }}
                className={cn(ROW_FRAME, ROW_SLIM, ROW_SLIM_RADIUS, openJobId === job.id ? ROW_ACTIVE : ROW_IDLE)}>
                <JobClientIcon client={job.client} className="size-4 shrink-0 opacity-60" />
                <span dir="auto" className="min-w-0 flex-1 truncate text-secondary-label text-sm">{job.title}</span>
                <span className="shrink-0 text-muted-foreground text-xs tabular-nums">{job.counts.total}</span>
              </button>
            </li>
          ))}
          {pages.loading || pages.error !== null || pages.next !== null ? (
            <li className="list-none">
              <button type="button" data-external-jobs-more={kind} disabled={pages.loading} onClick={() => void loadJobList(client, kind, pages.error === null || pages.failedMore)} className={LINE}>
                <span className="truncate">{pages.loading ? t("externalJobs.loadingJobs") : pages.error !== null ? pages.error + " " + t("externalJobs.retry") : t("externalJobs.more")}</span>
              </button>
            </li>
          ) : null}
        </ul>
      ) : null}
    </section>
  );
}
