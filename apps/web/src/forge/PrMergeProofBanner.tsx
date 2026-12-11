import { useState } from "react";
import type { PullRequestDiffResult } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index";

/** stale: the pages come from an older read than the one in flight (a refresh or a new head), so their verdict no longer stands. */
export function PrMergeProofBanner({ pages, loading, error, stale = false }: { pages: PullRequestDiffResult[]; loading: boolean; error: boolean; stale?: boolean }) {
  const t = useWebT();
  const [expanded, setExpanded] = useState(false);
  if (loading && !pages.length && !error) return null;
  if (stale && !error) return <section className="shrink-0 border-b border-border bg-background px-4 py-2 text-xs text-muted-foreground" aria-label={t("pullRequestPanel.hazardReport")} aria-busy="true"><span>{t("pullRequestPanel.hazardChecking")}</span></section>;
  const proofs = pages.map((page) => page.mergeProof);
  const unavailable = error || !pages.length || proofs.some((proof) => !proof);
  const findings = proofs.flatMap((proof) => proof?.findings ?? []);
  const incomplete = pages.some((page) => !page.mergeProof?.complete || page.mergeProof.findingsTruncated);
  const label = unavailable ? t("pullRequestPanel.hazardUnavailable") : findings.length ? t(findings.length === 1 ? "pullRequestPanel.hazardOne" : "pullRequestPanel.hazardMany", { count: findings.length }) : incomplete ? t("pullRequestPanel.hazardIncomplete") : t("pullRequestPanel.hazardClear");
  return <section className="shrink-0 border-b border-border bg-background px-4 py-2 text-xs text-foreground" aria-label={t("pullRequestPanel.hazardReport")}>
    <div className="flex items-center gap-2"><span>{label}</span>{findings.length > 0 && <button type="button" className="underline" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{t(expanded ? "pullRequestPanel.hazardHide" : "pullRequestPanel.hazardShow")}</button>}</div>
    {findings.length > 0 && (incomplete || unavailable) && <p>{t("pullRequestPanel.hazardIncomplete")}</p>}
    {expanded && <ul className="max-h-40 overflow-y-auto">{findings.map((finding, index) => <li key={`${finding.path}:${finding.line}:${finding.rule}:${index}`} className="mt-1"><span>{t(finding.severity === "block" ? "pullRequestPanel.hazardBlock" : "pullRequestPanel.hazardWarn")}</span>{" · "}<span>{finding.path}{finding.line === undefined ? "" : `:${finding.line}`}</span>{" · "}<span>{finding.rule}</span></li>)}</ul>}
  </section>;
}
