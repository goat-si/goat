import { useEffect, useRef, useState } from "react";
import type { IssueComment, IssueDetail, IssueRef, MachineRef } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import ChatMarkdown from "../../../components/ChatMarkdown";
import { Button } from "../../../components/ui/button";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { ForgePort } from "./forgePort.ts";
import { PullRequestLabelChip } from "./V1PullRequestDetailHeader.tsx";

function IssueComments({ port, cwd, issue, threadId, machine, count }: { port: ForgePort; cwd: string; issue: IssueRef; threadId: string | null; machine?: MachineRef | undefined; count: number }) {
  const t = useWebT();
  const [items, setItems] = useState<IssueComment[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const sequence = useRef(0);
  const load = (page: number) => {
    const getComments = port.getIssueComments;
    if (!getComments) return;
    const id = ++sequence.current;
    setLoading(true); setError(false);
    void getComments({ cwd, issue, page, ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }).then((result) => {
      if (sequence.current !== id) return;
      setItems((current) => [...result.items, ...current.filter((item) => !result.items.some((older) => older.id === item.id))]);
      setNext(result.hasOlder ? page - 1 : null);
    }).catch(() => { if (sequence.current === id) { setNext(page); setError(true); } }).finally(() => { if (sequence.current === id) setLoading(false); });
  };
  // ratchet-allow react-effect-hooks -- loads the newest bounded page and discards reads after unmount
  useEffect(() => {
    if (count > 0 && count <= 30000 && port.supportsIssueComments?.() && port.getIssueComments) load(Math.ceil(count / 30));
    return () => { sequence.current++; };
  }, [port, cwd, issue.host, issue.repository, issue.number, threadId, machine, count, attempt]);
  if (count === 0) return null;
  const unavailable = count > 30000 || !port.supportsIssueComments?.() || !port.getIssueComments;
  return <section className="space-y-2"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.issueComments")}</h3>
    {unavailable ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.issueCommentsUnavailable")}</p> : <>
      {next !== null ? <Button size="xs" variant="outline" disabled={loading} onClick={() => load(next)}>{error ? t("status.action.retry") : t("pullRequestPanel.issueOlderComments")}</Button> : null}
      {error && next === null ? <Button size="xs" variant="outline" onClick={() => setAttempt((n) => n + 1)}>{t("status.action.retry")}</Button> : null}
      {error ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueCommentsUnavailable")}</p> : null}
      {loading ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p> : null}
      {items.map((comment) => <article key={comment.id} className="space-y-1 border-t border-border/60 pt-2"><p className="text-xs text-muted-foreground">{comment.author ? `@${comment.author.login}` : "—"} · <time dateTime={comment.createdAt}>{new Date(comment.createdAt).toLocaleString()}</time></p><ChatMarkdown text={comment.body} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} fileActions={false} lineBreaks headingLevelOffset={3} className="text-xs leading-relaxed" visualScopeKey={`issue-comment:${comment.id}`} /></article>)}
    </>}
  </section>;
}

export function V1IssueDetailSurface({ port, cwd, issue, threadId, machine, onBack, backLabel }: {
  port: ForgePort; cwd: string; issue: IssueRef; threadId: string | null;
  machine?: MachineRef | undefined; onBack: () => void; backLabel?: string | undefined;
}) {
  const t = useWebT();
  const [detail, setDetail] = useState<IssueDetail | null>(null);
  const [error, setError] = useState(false);
  const [retry, setRetry] = useState(0);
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
    <div className="border-b border-border/60 px-3 py-2"><Button size="xs" variant="ghost" onClick={onBack}>{backLabel ?? t("pullRequestPanel.issueBack")}</Button></div>
    {error ? <div role="alert" className="p-3 text-xs text-destructive">{t("pullRequestPanel.issueUnavailable")} <Button size="xs" variant="outline" onClick={() => setRetry((n) => n + 1)}>{t("status.action.retry")}</Button></div>
      : !detail ? <p role="status" className="p-3 text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p>
      : <div className="min-h-0 space-y-4 overflow-auto p-3">
        <div><h2 className="text-base font-medium">{detail.title}</h2><p className="text-xs text-muted-foreground">{detail.repository} #{detail.number} · {t(detail.state === "open" ? "pullRequestPanel.issueOpen" : "pullRequestPanel.issueClosed")}{detail.author ? ` · @${detail.author.login}` : ""}</p></div>
        <div className="space-y-1"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.labels")}</h3><div className="flex flex-wrap gap-1">{detail.labels.map((label) => <PullRequestLabelChip key={label.name} label={label} />)}</div></div>
        <div className="space-y-1"><h3 className="text-xs text-muted-foreground">{t("pullRequestPanel.assignees")}</h3><p className="text-xs">{detail.assignees.map((actor) => `@${actor.login}`).join(", ")}</p></div>
        <section className="space-y-2"><h3 className="text-xs text-muted-foreground">{t("pullRequest.description")}</h3>{detail.body.trim() ? <ChatMarkdown text={detail.body} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} fileActions={false} lineBreaks headingLevelOffset={3} className="text-xs leading-relaxed" visualScopeKey={`issue:${issue.host}/${issue.repository}#${issue.number}`} /> : <p className="text-xs text-muted-foreground">{t("pullRequest.noDescription")}</p>}</section>
        <IssueComments port={port} cwd={cwd} issue={issue} threadId={threadId} machine={machine} count={detail.commentCount} />
      </div>}
  </div>;
}
