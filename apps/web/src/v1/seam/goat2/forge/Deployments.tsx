import { useState } from "react";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { Button } from "../../../components/ui/button";
import { AlertDialog, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle } from "../../../components/ui/alert-dialog";

type Page = { deployments: Array<{ id: number; environment: string; state: string | null; environmentUrl: string | null }>; pendingReviews: Array<{ runId: number; environments: Array<{ id: number; name: string }>; canApprove: boolean }>; truncated: boolean };
type Review = (runId: number, environmentIds: number[], state: "approved" | "rejected", comment: string) => Promise<boolean>;
const STATUS: Readonly<Record<string, WebTranslationKey>> = {
  error: "pullRequestPanel.deploymentsStatusError",
  failure: "pullRequestPanel.deploymentsStatusFailure",
  in_progress: "pullRequestPanel.deploymentsStatusInProgress",
  inactive: "pullRequestPanel.deploymentsStatusInactive",
  pending: "pullRequestPanel.deploymentsStatusPending",
  queued: "pullRequestPanel.deploymentsStatusQueued",
  success: "pullRequestPanel.deploymentsStatusSuccess",
};
function httpsUrl(value: string | null): string | undefined {
  if (!value) return undefined;
  try { const url = new URL(value); return url.protocol === "https:" && !url.username && !url.password ? url.href : undefined; } catch { return undefined; }
}

export function Deployments({ load, review, disabled = false, uncertain, message }: { load: () => Promise<Page>; review?: Review | undefined; disabled?: boolean; uncertain?: string | null | undefined; message?: string | null | undefined }) {
  const t = useWebT();
  const [data, setData] = useState<Page | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const [selected, setSelected] = useState<{ runId: number; environmentId: number; name: string; state: "approved" | "rejected" } | null>(null);
  const [comment, setComment] = useState("");
  const refresh = () => { setLoading(true); setError(false); void load().then(setData, () => setError(true)).finally(() => setLoading(false)); };
  return <><details className="space-y-2 text-xs" onToggle={(event) => { if (event.currentTarget.open && !data && !loading) refresh(); }}>
    <summary className="cursor-pointer font-medium">{t("pullRequestPanel.deploymentsTitle")}</summary>
    {loading ? <p>{t("pullRequestPanel.deploymentsLoading")}</p> : error ? <p role="alert">{t("pullRequestPanel.deploymentsError")}</p> : data ? <div className="space-y-2">
      {data.truncated ? <p>{t("pullRequestPanel.deploymentsTruncated")}</p> : null}
      {data.deployments.length === 0 && data.pendingReviews.length === 0 ? <p>{t("pullRequestPanel.deploymentsEmpty")}</p> : null}
      {data.deployments.map((deployment) => {
        const statusKey = deployment.state === null || !Object.hasOwn(STATUS, deployment.state) ? undefined : STATUS[deployment.state];
        return <div key={deployment.id} className="flex flex-wrap items-center gap-2"><span>{deployment.environment} · {deployment.state === null ? t("pullRequestPanel.deploymentsWaiting") : statusKey ? t(statusKey) : deployment.state}</span>{httpsUrl(deployment.environmentUrl) ? <a href={httpsUrl(deployment.environmentUrl)} target="_blank" rel="noopener noreferrer" className="underline">{t("pullRequestPanel.deploymentsOpen")}</a> : null}</div>;
      })}
      {data.pendingReviews.flatMap((pending) => pending.environments.map((environment) => <div key={`${pending.runId}:${environment.id}`} className="flex flex-wrap items-center gap-2"><span>{t("pullRequestPanel.deploymentsPending", { environment: environment.name })}</span>{pending.canApprove && review ? <><Button size="xs" variant="outline" disabled={disabled || !!uncertain} onClick={() => { setComment(""); setSelected({ runId: pending.runId, environmentId: environment.id, name: environment.name, state: "approved" }); }}>{t("pullRequestPanel.deploymentsApprove")}</Button><Button size="xs" variant="outline" disabled={disabled || !!uncertain} onClick={() => { setComment(""); setSelected({ runId: pending.runId, environmentId: environment.id, name: environment.name, state: "rejected" }); }}>{t("pullRequestPanel.deploymentsReject")}</Button></> : null}</div>))}
    </div> : null}
  </details><AlertDialog open={selected !== null} onOpenChange={(open) => { if (!open && !disabled) setSelected(null); }}><AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{selected?.state === "approved" ? t("pullRequestPanel.deploymentsConfirmApprove") : t("pullRequestPanel.deploymentsConfirmReject")}</AlertDialogTitle><AlertDialogDescription>{t("pullRequestPanel.deploymentsConfirmDescription", { environment: selected?.name ?? "" })}</AlertDialogDescription></AlertDialogHeader><label className="block px-6 pb-4 text-xs">{t("pullRequestPanel.deploymentsComment")}<textarea aria-label={t("pullRequestPanel.deploymentsComment")} maxLength={1024} value={comment} onChange={(event) => setComment(event.target.value)} className="w-full rounded border border-border bg-background p-2" /></label>{uncertain ? <p role="alert" className="px-6 pb-4 text-xs text-warning-foreground">{uncertain}</p> : message ? <p role="alert" className="px-6 pb-4 text-xs text-destructive">{message}</p> : null}<AlertDialogFooter><Button variant="outline" disabled={disabled} onClick={() => setSelected(null)}>{t("settings.archived.cancel")}</Button><Button disabled={disabled || !!uncertain} onClick={() => { if (selected && review) void review(selected.runId, [selected.environmentId], selected.state, comment).then((ok) => { if (ok) { setSelected(null); refresh(); } }); }}>{selected?.state === "approved" ? t("pullRequestPanel.deploymentsConfirmApprove") : t("pullRequestPanel.deploymentsConfirmReject")}</Button></AlertDialogFooter></AlertDialogPopup></AlertDialog></>;
}
