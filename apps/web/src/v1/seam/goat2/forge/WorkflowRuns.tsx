import { useState } from "react";
import type { PullRequestWorkflowRuns, WorkflowRun } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { Button } from "../../../components/ui/button";
import { WorkflowDispatch, type DispatchDefinition } from "./WorkflowDispatch.tsx";

type Load = (runId?: number) => Promise<PullRequestWorkflowRuns & { workflows?: DispatchDefinition[] }>;
function Jobs({ run, load, cancel, disabled }: { run: WorkflowRun; load: Load; cancel?: ((runId: number) => Promise<boolean>) | undefined; disabled: boolean }) {
  const t = useWebT();
  const [page, setPage] = useState<Awaited<ReturnType<Load>> | null>(null);
  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(false);
  const [armed, setArmed] = useState(false);
  const [cancelled, setCancelled] = useState(false);
  const cancellableEvent = ["push", "pull_request", "pull_request_target"].includes(run.event);
  return <div><details onToggle={(event) => {
    if (!event.currentTarget.open || page || loading) return;
    setLoading(true); setError(false);
    void load(run.id).then(setPage, () => setError(true)).finally(() => setLoading(false));
  }}>
    <summary className="cursor-pointer">{run.name} #{run.runNumber} · {t("pullRequestPanel.workflowRunsAttempt")} {run.attempt} · {run.status}{run.conclusion ? ` / ${run.conclusion}` : ""} · {run.event}</summary>
    <div className="space-y-1 pl-3 text-muted-foreground">
      <div>{t("pullRequestPanel.workflowRunsStarted")}: {run.startedAt ?? "–"} · {t("pullRequestPanel.workflowRunsUpdated")}: {run.updatedAt ?? "–"}</div>
      {safeHttpUrl(run.url) ? <a href={safeHttpUrl(run.url) ?? undefined} target="_blank" rel="noopener noreferrer" className="underline">{t("pullRequestPanel.workflowRunsOpen")}</a> : null}
      {page?.truncated ? <div>{t("pullRequestPanel.workflowRunsMoreJobs")}</div> : null}
      {loading ? <div>{t("pullRequestPanel.workflowRunsLoading")}</div> : error ? <div role="alert">{t("pullRequestPanel.workflowRunsError")}</div> : page?.jobs.length === 0 ? <div>{t("pullRequestPanel.workflowRunsEmptyJobs")}</div> : page?.jobs.map((job) => {
        const start = Date.parse(job.startedAt ?? ""), end = Date.parse(job.completedAt ?? "");
        const seconds = Number.isFinite(start) && Number.isFinite(end) && end >= start ? Math.floor((end - start) / 1000) : null;
        return <div key={job.id}>{job.name} · {job.status}{job.conclusion ? ` / ${job.conclusion}` : ""}{seconds === null ? "" : ` · ${seconds}s`}</div>;
      })}
    </div>
  </details>{cancelled ? <span className="text-muted-foreground">{t("pullRequestPanel.workflowRunsCancelRequested")}</span> : cancel && (run.status === "queued" || run.status === "in_progress") && !cancellableEvent ? <span className="text-muted-foreground">{t("pullRequestPanel.workflowRunsCancelUnsupportedEvent")}</span> : cancel && (run.status === "queued" || run.status === "in_progress") ? <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void cancel(run.id).then((ok) => { if (ok) setCancelled(true); }); }}>{t(armed ? "pullRequestPanel.workflowRunsConfirmCancel" : "pullRequestPanel.workflowRunsCancel")}</Button> : null}</div>;
}
export function WorkflowRuns({ load, cancel, dispatch, loadWorkflows, disabled = false }: { load: Load; cancel?: ((runId: number) => Promise<boolean>) | undefined; dispatch?: ((workflowId: number, inputs: Record<string, string>) => Promise<boolean>) | undefined; loadWorkflows?: (() => Promise<{ workflows: DispatchDefinition[]; truncated: boolean }>) | undefined; disabled?: boolean }) {
  const t = useWebT();
  const [page, setPage] = useState<Awaited<ReturnType<Load>> | null>(null);
  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(false);
  const [dispatchOpen, setDispatchOpen] = useState(false);
  const [workflows, setWorkflows] = useState<DispatchDefinition[] | null>(null);
  const [workflowTruncated, setWorkflowTruncated] = useState(false);
  const [dispatchError, setDispatchError] = useState(false);
  return <details className="space-y-2 text-xs" onToggle={(event) => {
    if (!event.currentTarget.open || page || loading) return;
    setLoading(true); setError(false);
    void load().then(setPage, () => setError(true)).finally(() => setLoading(false));
  }}>
    <summary className="cursor-pointer font-medium">{t("pullRequestPanel.workflowRunsTitle")}</summary>
    {dispatch && !dispatchOpen ? <Button type="button" size="xs" disabled={disabled} onClick={() => { setDispatchOpen(true); setDispatchError(false); if (page?.workflows) { setWorkflows(page.workflows); setWorkflowTruncated(page.truncated); } else if (loadWorkflows) void loadWorkflows().then((result) => { setWorkflows(result.workflows); setWorkflowTruncated(result.truncated); }, () => setDispatchError(true)); }}>{t("pullRequestPanel.workflowDispatchRun")}</Button> : null}
    {dispatch && dispatchOpen ? dispatchError ? <div><div role="alert">{t("pullRequestPanel.workflowDispatchError")}</div><Button type="button" size="xs" variant="outline" onClick={() => setDispatchOpen(false)}>{t("pullRequestPanel.workflowDispatchCancel")}</Button></div> : workflows ? <><span>{workflowTruncated ? t("pullRequestPanel.workflowDispatchTruncated") : null}</span><WorkflowDispatch workflows={workflows} disabled={disabled} dispatch={async (id, values) => { const ok = await dispatch(id, values); if (ok) void load().then(setPage, () => setError(true)); return ok; }} close={() => setDispatchOpen(false)} /></> : <div>{t("pullRequestPanel.workflowRunsLoading")}</div> : null}
    {page?.truncated ? <div>{t("pullRequestPanel.workflowRunsMoreRuns")}</div> : null}
    {loading ? <div>{t("pullRequestPanel.workflowRunsLoading")}</div> : error ? <div role="alert">{t("pullRequestPanel.workflowRunsError")}</div> : page?.runs.length === 0 ? <div>{t("pullRequestPanel.workflowRunsEmpty")}</div> : page?.runs.map((run) => <Jobs key={run.id} run={run} load={load} cancel={cancel} disabled={disabled} />)}
  </details>;
}
