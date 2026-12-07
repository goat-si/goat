import { useState } from "react";
import type { PullRequestWorkflowRuns, WorkflowRun } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { Button } from "../../../components/ui/button";

type Load = (runId?: number) => Promise<PullRequestWorkflowRuns>;
function Jobs({ run, load, cancel, disabled }: { run: WorkflowRun; load: Load; cancel?: ((runId: number) => Promise<boolean>) | undefined; disabled: boolean }) {
  const t = useWebT();
  const [jobs, setJobs] = useState<PullRequestWorkflowRuns["jobs"] | null>(null);
  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(false);
  const [armed, setArmed] = useState(false);
  const [cancelled, setCancelled] = useState(false);
  return <div><details onToggle={(event) => {
    if (!event.currentTarget.open || jobs || loading) return;
    setLoading(true); setError(false);
    void load(run.id).then((result) => setJobs(result.jobs), () => setError(true)).finally(() => setLoading(false));
  }}>
    <summary className="cursor-pointer">{run.name} #{run.runNumber} · {t("workflowRuns.attempt")} {run.attempt} · {run.status}{run.conclusion ? ` / ${run.conclusion}` : ""} · {run.event}</summary>
    <div className="space-y-1 pl-3 text-muted-foreground">
      <div>{t("workflowRuns.started")}: {run.startedAt ?? "–"} · {t("workflowRuns.updated")}: {run.updatedAt ?? "–"}</div>
      {safeHttpUrl(run.url) ? <a href={safeHttpUrl(run.url) ?? undefined} target="_blank" rel="noopener noreferrer" className="underline">{t("workflowRuns.open")}</a> : null}
      {loading ? <div>{t("workflowRuns.loading")}</div> : error ? <div role="alert">{t("workflowRuns.error")}</div> : jobs?.length === 0 ? <div>{t("workflowRuns.emptyJobs")}</div> : jobs?.map((job) => {
        const start = Date.parse(job.startedAt ?? ""), end = Date.parse(job.completedAt ?? "");
        const seconds = Number.isFinite(start) && Number.isFinite(end) && end >= start ? Math.floor((end - start) / 1000) : null;
        return <div key={job.id}>{job.name} · {job.status}{job.conclusion ? ` / ${job.conclusion}` : ""}{seconds === null ? "" : ` · ${seconds}s`}</div>;
      })}
    </div>
  </details>{cancelled ? <span className="text-muted-foreground">{t("workflowRuns.cancelRequested")}</span> : cancel && (run.status === "queued" || run.status === "in_progress") ? <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={() => { if (!armed) { setArmed(true); return; } setArmed(false); void cancel(run.id).then((ok) => { if (ok) setCancelled(true); }); }}>{t(armed ? "workflowRuns.confirmCancel" : "workflowRuns.cancel")}</Button> : null}</div>;
}
export function WorkflowRuns({ load, cancel, disabled = false }: { load: Load; cancel?: ((runId: number) => Promise<boolean>) | undefined; disabled?: boolean }) {
  const t = useWebT();
  const [runs, setRuns] = useState<PullRequestWorkflowRuns["runs"] | null>(null);
  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(false);
  return <details className="space-y-2 text-xs" onToggle={(event) => {
    if (!event.currentTarget.open || runs || loading) return;
    setLoading(true); setError(false);
    void load().then((result) => setRuns(result.runs), () => setError(true)).finally(() => setLoading(false));
  }}>
    <summary className="cursor-pointer font-medium">{t("workflowRuns.title")}</summary>
    {loading ? <div>{t("workflowRuns.loading")}</div> : error ? <div role="alert">{t("workflowRuns.error")}</div> : runs?.length === 0 ? <div>{t("workflowRuns.empty")}</div> : runs?.map((run) => <Jobs key={run.id} run={run} load={load} cancel={cancel} disabled={disabled} />)}
  </details>;
}
