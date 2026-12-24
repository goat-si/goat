import { useWebT } from "../i18n/index";
// GOAT 2 async boundary for the lifted GOAT 1 timeline.
import { useEffect, useState } from "react";
import type { PullRequestActivity, PullRequestDetail, PullRequestRef } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { PullRequestMarkdownContext } from "../components/pullRequest/PullRequestMarkdown";
import { pullRequestMarkdownPlugins } from "../components/pullRequest/pullRequestMarkdown.logic";
import { PullRequestTimelineTab } from "../components/pullRequest/PullRequestTimelineTab";
import type { ForgePort } from "./forgePort.ts";
import { localizeForgeError } from "./localizeForgeError.ts";
export function V1PullRequestTimeline({ port, cwd, threadId, reference, detail, refreshTick, version, onOpenCommit }: { port: ForgePort; cwd: string; threadId: string | null; reference: PullRequestRef; detail: PullRequestDetail; refreshTick: number; version: number; onOpenCommit?: ((oid: string) => void) | undefined }) {
  const t = useWebT();
  const [activity, setActivity] = useState<PullRequestActivity | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  // ratchet-allow react-effect-hooks -- v1 timeline loads asynchronous activity and cancels stale requests when the PR changes.
  useEffect(() => {
    let cancelled = false;
    setError(null);
    void port.getPullRequestTimeline?.({ cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(refreshTick || retry ? { refresh: true } : {}) }).then((value) => { if (!cancelled) setActivity(value); }).catch((err: unknown) => { if (!cancelled) setError(err instanceof Error ? localizeForgeError(err.message) : t("pullRequestPanel.timelineLoadFailed")); });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, refreshTick, retry, version]);
  if (error && !activity) return <div className="space-y-2 text-center"><p className="text-destructive text-xs">{error}</p><Button size="xs" variant="outline" onClick={() => setRetry((value) => value + 1)}>{t("status.action.retry")}</Button></div>;
  if (!activity) return <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.loadingTimeline")}</p>;
  const definition = sourceControlClients.findByChangeRequestUrl(detail.summary.url);
  const markdownContext = {
    remarkPlugins: pullRequestMarkdownPlugins(definition ? { provider: definition.kind, url: detail.summary.url } : null),
    lineBreaks: definition?.hardLineBreaks ?? false,
    threadRef: null,
    repository: detail.summary.repository,
  };
  return <PullRequestMarkdownContext value={markdownContext}>{error ? <div role="alert" className="text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={() => setRetry((value) => value + 1)}>{t("status.action.retry")}</Button></div> : null}<PullRequestTimelineTab onOpenCommit={onOpenCommit} activity={activity} summary={detail.summary} cwd={cwd} lifecycle={detail as PullRequestDetail & { createdAt?: string | null; mergedAt?: string | null; closedAt?: string | null }} /></PullRequestMarkdownContext>;
}
