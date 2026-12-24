// "Past external jobs · N": one closed line under the thread list. Opening it reads one page of jobs and none of their threads.
import { useState } from "react";
import { ChevronDownIcon, ChevronRightIcon } from "../components/solar/index.tsx";
import { ROW_ACTIVE, ROW_FRAME, ROW_IDLE, ROW_SLIM, ROW_SLIM_RADIUS } from "../sidebar/sidebarRowFrame.ts";
import "../i18n/groups/externalJobs.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils.ts";
import { JobClientIcon } from "./JobClientIcon.tsx";
import { loadPastJobs, useJobs, usePastJobs, type JobsHost } from "./jobsStore.ts";

const LINE = "flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-(--radius-control) px-2 text-left font-medium text-sidebar-muted-foreground text-xs outline-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:cursor-default";

export function PastExternalJobs({ client, openJobId, onOpenJob }: { readonly client: JobsHost | null; readonly openJobId: string | null; readonly onOpenJob: (jobId: string) => void }) {
  const t = useWebT();
  const { pastCount } = useJobs(client);
  const [open, setOpen] = useState(false);
  const pages = usePastJobs(client, open);
  if (!client || pastCount === 0) return null;
  const Chevron = open ? ChevronDownIcon : ChevronRightIcon;
  return (
    <section data-past-external-jobs="" aria-label={t("externalJobs.past", { count: pastCount })} className="mx-0.5 flex min-h-0 shrink-0 flex-col px-1">
      <button type="button" data-past-external-jobs-toggle="" aria-expanded={open} onClick={() => setOpen(!open)} className={LINE}>
        <Chevron aria-hidden className="size-3.5 shrink-0 opacity-75" /><span className="truncate tabular-nums">{t("externalJobs.past", { count: pastCount })}</span>
      </button>
      {open ? (
        <ul aria-busy={pages.loading} className="flex max-h-64 min-h-0 flex-col gap-px overflow-y-auto">
          {pages.jobs.map((job) => (
            <li key={job.id} className="list-none">
              <button type="button" data-past-external-job={job.id} aria-current={openJobId === job.id ? "page" : undefined} onClick={() => onOpenJob(job.id)}
                className={cn(ROW_FRAME, ROW_SLIM, ROW_SLIM_RADIUS, openJobId === job.id ? ROW_ACTIVE : ROW_IDLE)}>
                <JobClientIcon client={job.client} className="size-4 shrink-0 opacity-60" />
                <span dir="auto" className="min-w-0 flex-1 truncate text-secondary-label text-sm">{job.title}</span>
                <span className="shrink-0 text-muted-foreground text-xs tabular-nums">{job.counts.total}</span>
              </button>
            </li>
          ))}
          {pages.loading || pages.error !== null || pages.next !== null ? (
            <li className="list-none">
              <button type="button" data-past-external-jobs-more="" disabled={pages.loading} onClick={() => void loadPastJobs(client, pages.jobs.length > 0)} className={LINE}>
                <span className="truncate">{pages.loading ? t("externalJobs.loadingJobs") : pages.error !== null ? pages.error + " " + t("externalJobs.retry") : t("externalJobs.more")}</span>
              </button>
            </li>
          ) : null}
        </ul>
      ) : null}
    </section>
  );
}
