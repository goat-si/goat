// One external job in the Threads sidebar: the coordinator thread's row (same frame, lines, status mark and fold bar) without the
// actions only a thread has. Pressing it opens the job (JobMissionControl.tsx).
import type { ReactNode } from "react";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { GitBranchIcon } from "../components/solar/index.tsx";
import { ROW_ACTIVE, ROW_CARD_BODY, ROW_DETAIL_LINE, ROW_FRAME, ROW_IDLE, ROW_LINE_1, ROW_LINE_2, ROW_SLIM, rowCardHeight } from "../components/sidebar/sidebarRowFrame.ts";
import "../i18n/groups/externalJobs.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { TopSectionRowStatus } from "../sidebar/TopSectionRowStatus.tsx";
import { textDirection } from "../textDirection.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { JobClientIcon } from "./JobClientIcon.tsx";
import { useJobThreads, type JobsHost } from "./jobsStore.ts";
import type { ExternalJob } from "./model.ts";

interface Props {
  readonly client: JobsHost | null;
  readonly job: ExternalJob;
  readonly thread: EnvironmentThreadShell;
  readonly card: Goat2SidebarCard;
  readonly rowKey: string;
  readonly projectName: string | null;
  readonly active: boolean;
  readonly slim: boolean;
  readonly detailLine: boolean;
  readonly navigationParent: string | undefined;
  readonly childAttention: "approval" | "input" | undefined;
  readonly expanded: boolean;
  readonly launchGroup: ReactNode;
  readonly onOpen: () => void;
  readonly onMenu: (position: { x: number; y: number }) => void;
}

/** Under an open fold bar while its first threads are on their way, or did not come. */
function FirstThreads({ client, jobId }: { readonly client: JobsHost; readonly jobId: string }) {
  const t = useWebT();
  const { detail, loading, error } = useJobThreads(client, jobId);
  if (error === null && (detail || !loading)) return null;
  return <p role="status" data-job-threads={error === null ? "loading" : "failed"} className="px-3 py-1 pl-7 text-sidebar-muted-foreground text-xs">{error ?? t("externalJobs.loading")}</p>;
}

export function ExternalJobRow(props: Props) {
  const t = useWebT();
  const { job, active, slim } = props;
  const origin = [props.projectName, job.client.label].filter(Boolean).join(" · ");
  const title = <span dir={textDirection(job.title)} className={cn("min-w-0 flex-1 truncate text-start font-medium text-sm", slim ? "text-secondary-label/70 group-hover/sidebar-row:text-foreground" : "text-foreground/90")}>{job.title}</span>;
  const badge = <span data-job-badge="" className="shrink-0 text-muted-foreground text-xs">{t("externalJobs.badge")}</span>;
  const status = <TopSectionRowStatus thread={props.thread} card={props.card} threadKey={props.rowKey} childAttention={props.childAttention} />;
  return (
    <li data-thread-item={props.rowKey} data-external-job={job.id} className={cn("list-none", !slim && "py-0.5")}>
      <div
        role="button" tabIndex={0} data-sidebar-row={props.rowKey} data-sidebar-parent={props.navigationParent} aria-current={active ? "page" : undefined}
        aria-label={[job.title, t("externalJobs.badge"), origin].join(", ")}
        onClick={props.onOpen}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget || isImeComposingEvent(event) || (event.key !== "Enter" && event.key !== " ")) return;
          event.preventDefault();
          props.onOpen();
        }}
        onContextMenu={(event) => { event.preventDefault(); props.onMenu({ x: event.clientX, y: event.clientY }); }}
        className={cn(ROW_FRAME, active ? ROW_ACTIVE : ROW_IDLE, slim && ROW_SLIM)}
      >
        {slim ? <><JobClientIcon client={job.client} className="size-4 shrink-0 opacity-60" />{title}{badge}{status}</> : (
          <div className={cn(ROW_CARD_BODY, rowCardHeight(props.detailLine))}>
            <div className={ROW_LINE_1}><JobClientIcon client={job.client} className="size-3.5 shrink-0 opacity-60" />{title}{badge}{status}</div>
            <div className={ROW_LINE_2}><span data-job-origin="" className="min-w-0 flex-1 truncate">{origin}</span></div>
            {props.detailLine ? <div data-sidebar-row-detail="" className={ROW_DETAIL_LINE}>{job.branch ? <><GitBranchIcon aria-hidden className="size-3 shrink-0" /><span className="min-w-0 flex-1 truncate">{job.branch}</span></> : null}</div> : null}
          </div>
        )}
      </div>
      {props.launchGroup}
      {props.expanded && props.client ? <FirstThreads client={props.client} jobId={job.id} /> : null}
    </li>
  );
}
