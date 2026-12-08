// Adapted from T3 Code IssueLinkPreview.tsx @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import { lazy, Suspense, useEffect, useState, type ComponentPropsWithoutRef, type ReactElement } from "react";
import type { IssueDetail } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { useWebT } from "../../../../i18n/index.ts";
import { PreviewCard, PreviewCardPopup, PreviewCardTrigger } from "../../../components/ui/preview-card";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { Button } from "../../../components/ui/button";
import { Dialog, DialogPopup, DialogTitle } from "../../../components/ui/dialog";
import { normalizePullRequestInput, resolveForgeCwd } from "../../state/pullRequests";
import { useForgePort } from "../../goat2/forge/forgePort";
import { IssuePreviewActions } from "../../goat2/forge/IssueWriteControls";
import { issueExecutor } from "../../goat2/forge/issueWritePort";
const V1IssueDetailSurface = lazy(() => import("../../goat2/forge/V1IssueDetailSurface.tsx").then((m) => ({ default: m.V1IssueDetailSurface })));

type Project = { readonly id: string; readonly environmentId: string; readonly repositoryIdentity?: { readonly provider?: string; readonly canonicalKey: string } | null | undefined };
type Target = { projectId: string; host: string; repository: string; number: number };
type Link = ReactElement<ComponentPropsWithoutRef<"a">>;

/** Only a configured GitHub project on the link's authority can lend its forge context. */
export function resolveIssuePreviewTarget(url: string, projects: ReadonlyArray<Project>, environmentId: string | null): Target | null {
  if (!environmentId) return null;
  let parsed: URL;
  try { parsed = new URL(url); } catch { return null; }
  if (parsed.protocol !== "https:" || parsed.username || parsed.password) return null;
  const segments = parsed.pathname.split("/").filter(Boolean);
  if (segments.length !== 4 || segments[2] !== "issues" || !/^[1-9][0-9]*$/u.test(segments[3] ?? "") || !/^[A-Za-z0-9_.-]+$/u.test(segments[0] ?? "") || !/^[A-Za-z0-9_.-]+$/u.test(segments[1] ?? "") || segments.slice(0, 2).some((part) => part === "." || part === "..")) return null;
  const number = Number(segments[3]); if (!Number.isSafeInteger(number) || number > 4294967295) return null;
  const repository = `${segments[0]}/${segments[1]}`;
  const candidates = projects.filter((project) => {
    if (project.environmentId !== environmentId || project.repositoryIdentity?.provider !== "github") return false;
    const authority = project.repositoryIdentity.canonicalKey.split("/")[0];
    try { const host = new URL(`https://${authority}`); return host.host.toLowerCase() === parsed.host.toLowerCase() && host.pathname === "/" && !host.username && !host.password && !host.search && !host.hash; } catch { return false; }
  });
  const project = candidates.find((item) => item.repositoryIdentity?.canonicalKey.toLowerCase() === `${parsed.host}/${repository}`.toLowerCase()) ?? candidates[0];
  return project ? { projectId: project.id, host: parsed.host.toLowerCase(), repository, number } : null;
}

export function IssueLinkPreview({ link, originalUrl, target, cwd, threadId }: { link: Link; originalUrl: string; target: Target; cwd?: string | null | undefined; threadId?: string | undefined }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [detailOpen, setDetailOpen] = useState(false);
  const [loaded, setLoaded] = useState<{ key: string; detail: IssueDetail | null } | null>(null);
  const [refresh, setRefresh] = useState(0);
  const [uncertainKey, setUncertainKey] = useState<string | null>(null);
  const [pendingKey, setPendingKey] = useState<string | null>(null);
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const normalized = normalizePullRequestInput({ ...target, ...(cwd ? { cwd } : {}) });
  const resolvedCwd = normalized ? resolveForgeCwd(normalized, client) : null;
  const key = JSON.stringify([target.host, target.repository, target.number, resolvedCwd, threadId, version]);
  const actionKey = JSON.stringify([target.host.toLowerCase(), target.repository.toLowerCase(), target.number, resolvedCwd, threadId]);
  // ratchet-allow react-effect-hooks -- fetch only while the issue preview is open and discard stale responses.
  useEffect(() => {
    let cancelled = false;
    if (open && enabled && resolvedCwd && port.supportsIssueGet?.() && port.getIssue) {
      void port.getIssue({ cwd: resolvedCwd, issue: { host: target.host, repository: target.repository, number: target.number }, ...(threadId ? { threadId } : {}) }).then((detail) => { if (!cancelled) setLoaded({ key, detail }); }, () => { if (!cancelled) setLoaded({ key, detail: null }); });
    }
    return () => { cancelled = true; };
  }, [open, enabled, resolvedCwd, port, target.host, target.repository, target.number, threadId, key, refresh]);
  const detail = open && loaded?.key === key ? loaded.detail : null;
  const author = detail?.author;
  const authorLabel = author?.name && author.name !== author.login ? `${author.name} (@${author.login})` : author?.login;
  return <><PreviewCard open={open} onOpenChange={(next) => { setOpen(next); if (!next) setLoaded(null); }}>
    <Tooltip open={open && !detail ? undefined : false}><PreviewCardTrigger render={<TooltipTrigger render={link} />} delay={350} closeDelay={120} /><TooltipPopup side="top">{originalUrl}</TooltipPopup></Tooltip>
    {detail ? <PreviewCardPopup align="center" className="w-80 max-w-[calc(100vw-2rem)]"><div className="p-3" data-issue-preview="">
      <div className="flex min-w-0 items-center gap-1.5 text-2xs text-muted-foreground"><span className="min-w-0 truncate">{detail.repository}</span><span className="shrink-0">#{detail.number}</span><span aria-hidden>·</span><svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} className="size-3"><circle cx="12" cy="12" r="9" />{detail.state === "open" ? <circle cx="12" cy="12" r="2" /> : <path d="m8 12 3 3 5-6" />}</svg><span>{t(detail.state === "open" ? "pullRequestPanel.issueOpen" : "pullRequestPanel.issueClosed")}</span></div>
      <p className="mt-1 text-sm font-medium leading-snug text-foreground text-pretty">{detail.title}</p>
      {authorLabel ? <div className="mt-2 text-xs text-muted-foreground">{authorLabel}</div> : null}
      {detail.labels.length ? <div className="mt-2 flex flex-wrap gap-1">{detail.labels.slice(0, 5).map((label) => <span key={label.name} className="rounded-full border border-border bg-muted px-2 text-2xs text-muted-foreground">{label.name}</span>)}{detail.labels.length > 5 ? <span className="text-2xs text-muted-foreground">+{detail.labels.length - 5}</span> : null}</div> : null}
      <Button size="xs" variant="outline" className="mt-3" onClick={() => { setOpen(false); setDetailOpen(true); }}>{t("pullRequestPanel.issueOpenDetail")}</Button>
      {uncertainKey === actionKey ? <div className="mt-2 space-y-2"><p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueUnknown")}</p><Button size="xs" variant="outline" onClick={() => { setUncertainKey(null); setLoaded(null); setRefresh((value) => value + 1); }}>{t("pullRequestPanel.issueChecked")}</Button></div> : null}
      {resolvedCwd && port.supportsIssueWrite?.() && port.issueWrite ? <IssuePreviewActions key={`${actionKey}:${uncertainKey === actionKey ? "uncertain" : "ready"}`} target={{ cwd: resolvedCwd, host: target.host, repository: target.repository, number: target.number, ...(threadId ? { threadId } : {}) }} state={detail.state} issue={{ title: detail.title, body: detail.body, labels: detail.labels.map((item) => item.name), assignees: detail.assignees.map((item) => item.login) }} execute={issueExecutor(port)} blocked={uncertainKey === actionKey || pendingKey === actionKey} onPendingChange={(pending) => setPendingKey((current) => pending ? actionKey : current === actionKey ? null : current)} onUncertain={() => setUncertainKey(actionKey)} onChanged={() => { setLoaded(null); setRefresh((value) => value + 1); }} /> : null}
    </div></PreviewCardPopup> : null}
  </PreviewCard><Dialog open={detailOpen} onOpenChange={setDetailOpen}><DialogPopup className="flex h-[min(80vh,48rem)] w-full max-w-3xl flex-col overflow-hidden p-0" showCloseButton={false}><DialogTitle className="sr-only">{t("pullRequestPanel.issueOpenDetail")}</DialogTitle>{detailOpen && resolvedCwd ? <Suspense fallback={<p role="status" className="p-3 text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p>}><V1IssueDetailSurface port={port} cwd={resolvedCwd} issue={{ host: target.host, repository: target.repository, number: target.number }} threadId={threadId ?? null} onBack={() => setDetailOpen(false)} backLabel={t("pullRequestPanel.issueClose")} /></Suspense> : null}</DialogPopup></Dialog></>;
}
