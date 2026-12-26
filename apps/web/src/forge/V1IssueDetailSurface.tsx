import { useEffect, useRef, useState, type ReactNode } from "react";
import type { IssueComment, IssueDetail, IssueRef, MachineRef } from "@goat2/contracts-rs";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { uiTimeLocale } from "../timestampFormat.ts";
import ChatMarkdown from "../components/ChatMarkdown";
import { Button } from "../components/ui/button";
import { cn } from "../lib/utils";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import type { ForgePort } from "./forgePort.ts";
import { PullRequestLabelChip } from "./V1PullRequestDetailHeader.tsx";
import { IssueDetailActions } from "./IssueWriteControls.tsx";
import { issueExecutor, useIssueWrite } from "./issueWritePort.ts";

// Twenty bounded comments per page; only three pages are retained.
const MAX_COMMENT_PAGES = 3;
function IssueComments({ port, cwd, issue, threadId, machine }: { port: ForgePort; cwd: string; issue: IssueRef; threadId: string | null; machine?: MachineRef | undefined }) {
  const t = useWebT();
  const locale = useWebLocale();
  const [pages, setPages] = useState<Array<{ page: number; items: IssueComment[] }>>([]);
  const [latest, setLatest] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState<{ page: number; direction: "initial" | "older" | "newer" } | null>(null);
  const sequence = useRef(0);
  const load = (page: number, direction: "initial" | "older" | "newer") => {
    const getComments = port.getIssueComments;
    if (!getComments) return;
    const id = ++sequence.current;
    setLoading(true); setFailure(null);
    void getComments({ cwd, issue, page, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }).then((result) => {
      if (sequence.current !== id) return;
      const actual = result.page ?? (page === 0 ? null : page);
      if (actual === null || !Number.isSafeInteger(actual) || actual < 1 || actual > 15000 || result.items.length > 20) throw new Error("invalid comment page");
      if (direction === "initial") { setPages([{ page: actual, items: result.items }]); setLatest(actual); return; }
      setPages((current) => {
        const merged = [...current.filter((item) => item.page !== actual), { page: actual, items: result.items }].sort((a, b) => a.page - b.page);
        return direction === "older" ? merged.slice(0, MAX_COMMENT_PAGES) : merged.slice(-MAX_COMMENT_PAGES);
      });
    }).catch(() => { if (sequence.current === id) setFailure({ page, direction }); }).finally(() => { if (sequence.current === id) setLoading(false); });
  };
  // ratchet-allow react-effect-hooks -- asks the server for its latest page, ignoring stale detail counts
  useEffect(() => {
    if (port.supportsIssueComments?.() && port.getIssueComments) load(0, "initial");
    return () => { sequence.current++; };
  }, [port, cwd, issue.host, issue.repository, issue.number, threadId, machine]);
  const unavailable = !port.supportsIssueComments?.() || !port.getIssueComments;
  const first = pages[0]?.page, last = pages.at(-1)?.page;
  const items = pages.flatMap((entry) => entry.items).filter((item, index, all) => all.findIndex((candidate) => candidate.id === item.id) === index);
  return <section className="space-y-2"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.issueComments")}</h3>
    {unavailable ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.issueCommentsUnavailable")}</p> : <>
      {failure ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueCommentsUnavailable")} <Button size="xs" variant="outline" disabled={loading} onClick={() => load(failure.page, failure.direction)}>{t("status.action.retry")}</Button></p> : null}
      {first !== undefined && first > 1 ? <Button size="xs" variant="outline" disabled={loading} onClick={() => load(first - 1, "older")}>{t("pullRequestPanel.issueOlderComments")}</Button> : null}
      {loading ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p> : null}
      {!loading && !failure && pages.length > 0 && items.length === 0 ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.issueNoComments")}</p> : null}
      {items.map((comment) => <article key={comment.id} className="space-y-1 border-t border-border/60 pt-2"><p className="text-xs text-muted-foreground">{comment.author ? `@${comment.author.login}` : "—"} · <time dateTime={comment.createdAt}>{new Date(comment.createdAt).toLocaleString(uiTimeLocale(locale))}</time></p><ChatMarkdown text={comment.body} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} fileActions={false} lineBreaks headingLevelOffset={3} className="text-xs leading-relaxed" visualScopeKey={`issue-comment:${comment.id}`} />{comment.truncated ? <TruncatedNotice url={comment.url} /> : null}</article>)}
      {last !== undefined && latest !== null && last < latest ? <Button size="xs" variant="outline" disabled={loading} onClick={() => load(last + 1, "newer")}>{t("pullRequestPanel.issueNewerComments")}</Button> : null}
    </>}
  </section>;
}

function TruncatedNotice({ url }: { url: string }) {
  const t = useWebT();
  const safe = safeHttpUrl(url);
  return <p className="text-xs text-muted-foreground">{t("pullRequestPanel.issueTextTruncated")} {safe ? <a className="underline" href={safe} target="_blank" rel="noopener noreferrer">{t("pullRequestPanel.issueOpenOnGithub")}</a> : null}</p>;
}

export function V1IssueDetailSurface({ port, cwd, issue, threadId, machine, onBack, backLabel, paneControls, headerInset = "panel" }: {
  port: ForgePort; cwd: string; issue: IssueRef; threadId: string | null;
  machine?: MachineRef | undefined; onBack: () => void; backLabel?: string | undefined;
  /** Same as V1PullRequestDetailSurface: the hosting pane's controls and the header's top inset. */
  paneControls?: ReactNode; headerInset?: "panel" | "page" | undefined;
}) {
  const t = useWebT();
  const issueWrite = useIssueWrite(port);
  const [detail, setDetail] = useState<IssueDetail | null>(null);
  const [error, setError] = useState(false);
  const [retry, setRetry] = useState(0);
  const [uncertainKey, setUncertainKey] = useState<string | null>(null);
  const [pendingKey, setPendingKey] = useState<string | null>(null);
  const actionKey = JSON.stringify([cwd, issue.host.toLowerCase(), issue.repository.toLowerCase(), issue.number, threadId, machine?.nodeId]);
  // ratchet-allow react-effect-hooks -- reads the selected issue and discards responses after the selection changes
  useEffect(() => {
    let cancelled = false;
    setDetail(null); setError(false);
    if (!port.getIssue || !port.supportsIssueGet?.()) { setError(true); return; }
    void port.getIssue({ cwd, issue, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) })
      .then((value) => { if (!cancelled) setDetail(value); })
      .catch(() => { if (!cancelled) setError(true); });
    return () => { cancelled = true; };
  }, [port, cwd, issue.host, issue.repository, issue.number, threadId, machine, retry]);
  return <div data-issue-detail="" className="flex min-h-0 min-w-0 flex-1 flex-col bg-background text-foreground">
    <div data-issue-detail-header-row="" className={cn("flex items-center justify-between gap-2 border-b border-border/60 px-3 pb-2", headerInset === "page" ? "min-h-7 pt-5 box-content" : "pt-2")}><Button size="xs" variant="ghost" onClick={onBack}>{backLabel ?? t("pullRequestPanel.issueBack")}</Button>{paneControls ? <div className="flex shrink-0 items-center gap-1">{paneControls}</div> : null}</div>
    {error ? <div role="alert" className="p-3 text-xs text-destructive">{t("pullRequestPanel.issueUnavailable")} <Button size="xs" variant="outline" onClick={() => setRetry((n) => n + 1)}>{t("status.action.retry")}</Button></div>
      : !detail ? <p role="status" className="p-3 text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p>
      : <div className="min-h-0 space-y-4 overflow-auto p-3">
        <div><h2 className="text-base font-medium">{detail.title}</h2><p className="text-xs text-muted-foreground">{detail.repository} #{detail.number} · {t(detail.state === "open" ? "pullRequestPanel.issueOpen" : "pullRequestPanel.issueClosed")}{detail.author ? ` · @${detail.author.login}` : ""}</p></div>
        <div className="space-y-1"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.labels")}</h3><div className="flex flex-wrap gap-1">{detail.labels.map((label) => <PullRequestLabelChip key={label.name} label={label} />)}</div></div>
        <div className="space-y-1"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.assignees")}</h3><p className="text-xs">{detail.assignees.map((actor) => `@${actor.login}`).join(", ")}</p></div>
        <section className="space-y-2"><h3 className="text-xs text-muted-foreground">{t("pullRequest.description")}</h3>{detail.body.trim() ? <ChatMarkdown text={detail.body} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} fileActions={false} lineBreaks headingLevelOffset={3} className="text-xs leading-relaxed" visualScopeKey={`issue:${issue.host}/${issue.repository}#${issue.number}`} /> : <p className="text-xs text-muted-foreground">{t("pullRequest.noDescription")}</p>}{detail.bodyTruncated ? <TruncatedNotice url={detail.url} /> : null}</section>
        <IssueComments key={retry} port={port} cwd={cwd} issue={issue} threadId={threadId} machine={machine} />
        {uncertainKey === actionKey ? <div className="space-y-2"><p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueUnknown")}</p><Button size="xs" variant="outline" onClick={() => { setUncertainKey(null); setRetry((value) => value + 1); }}>{t("pullRequestPanel.issueChecked")}</Button></div> : null}
        {issueWrite.shown ? <IssueDetailActions online={issueWrite.online} key={`${actionKey}:${uncertainKey === actionKey ? "uncertain" : "ready"}`} target={{ cwd, host: issue.host, repository: issue.repository, number: issue.number, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }} state={detail.state} {...(detail.bodyTruncated ? {} : { issue: { title: detail.title, body: detail.body, labels: detail.labels.map((item) => item.name), assignees: detail.assignees.map((item) => item.login) } })} allowMetadata={detail.labels.length < 100 && detail.assignees.length < 100} execute={issueExecutor(port)} blocked={uncertainKey === actionKey || pendingKey === actionKey} onPendingChange={(pending) => setPendingKey((current) => pending ? actionKey : current === actionKey ? null : current)} onUncertain={() => setUncertainKey(actionKey)} onChanged={() => setRetry((value) => value + 1)} /> : null}
      </div>}
  </div>;
}
