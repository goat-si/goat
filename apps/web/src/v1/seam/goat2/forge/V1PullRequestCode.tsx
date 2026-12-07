import { useWebT } from "../../../../i18n/index";
// GOAT 2 data boundary for the lifted GOAT 1 PR Code tab.
import { useEffect, useRef, useState } from "react";
import { parsePullRequestAnchor, pullRequestLinkCommit } from "@goat/shared/pullRequestAnchor";
import type { PullRequestActivity, PullRequestDiffResult, PullRequestRef } from "@goat2/contracts-rs";
import { Button } from "../../../components/ui/button";
import { PullRequestCodeTab } from "../../../components/pullRequest/PullRequestCodeTab";
import type { ForgePort } from "./forgePort.ts";
import { newId } from "../../../../host/client.ts";
import { toastManager } from "../../../components/ui/toast";

type DiffInput = Parameters<NonNullable<ForgePort["getPullRequestDiff"]>>[0];
export function V1PullRequestCode({ port, cwd, reference, threadId, version, refreshTick, initialCommit, onSelectedCommitChange, revealUrl, onRevealSettled, viewedEnabled }: { port: ForgePort; cwd: string; reference: PullRequestRef; threadId: string | null; version: number; refreshTick: number; initialCommit: string | null; onSelectedCommitChange: (oid: string | null) => void; revealUrl?: string | undefined; onRevealSettled?: ((url: string) => void) | undefined; viewedEnabled: boolean }) {
  const t = useWebT();
  const [commit, setCommit] = useState<string | null>(() => {
    const anchor = parsePullRequestAnchor(revealUrl);
    return anchor?.kind === "diff" || anchor?.kind === "code" ? pullRequestLinkCommit(revealUrl) : initialCommit;
  });
  const [activity, setActivity] = useState<PullRequestActivity | null>(null);
  const [activityError, setActivityError] = useState<string | null>(null);
  const [activityRetry, setActivityRetry] = useState(0);
  const [pages, setPages] = useState<PullRequestDiffResult[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const [cursor, setCursor] = useState<string | null>(null);
  const [generation, setGeneration] = useState(0);
  const [withheld, setWithheld] = useState<Record<string, { status: "loading" | "error" | "empty" | "loaded"; result?: PullRequestDiffResult }>>({});
  const [seenVersion, setSeenVersion] = useState(version);
  if (seenVersion !== version) { setSeenVersion(version); setCursor(null); setWithheld({}); }
  const selectionGeneration = useRef(0);
  const base = { cwd, pullRequest: reference, ...(threadId ? { threadId } : {}) };
  const [viewed, setViewed] = useState<Awaited<ReturnType<NonNullable<ForgePort["getPullRequestViewedFiles"]>>> | null>(null);
  const [viewedError, setViewedError] = useState(false);
  const [viewedPending, setViewedPending] = useState(false);
  const [viewedUncertainAt, setViewedUncertainAt] = useState<number | null>(null);
  const viewedWritePending = useRef(false);
  const toggleViewed = async (path: string, checked: boolean) => {
    if (!port.setPrFileViewed || viewedWritePending.current || !viewed) return;
    const previous = viewed.files.find((file) => file.path === path);
    if (!previous) return;
    viewedWritePending.current = true; setViewedPending(true);
    setViewed((current) => current && ({ ...current, files: current.files.map((file) => file.path === path ? { ...file, state: checked ? "viewed" : "unviewed" } : file) }));
    try { await port.setPrFileViewed({ ...base, input: { path, viewed: checked } }, newId()); }
    catch (error: unknown) {
      setViewed((current) => current && ({ ...current, files: current.files.map((file) => file.path === path ? previous : file) }));
      const detail = error as { code?: string; reason?: string } | null;
      const unknown = detail?.code === "unknown_outcome" || detail?.reason === "unknown_outcome";
      if (unknown) setViewedUncertainAt(refreshTick);
      toastManager.add({ type: "error", title: t(unknown ? "pullRequestPanel.actionUncertain" : "pullRequestPanel.actionFailed") });
    } finally { viewedWritePending.current = false; setViewedPending(false); }
  };
  // ratchet-allow react-effect-hooks -- viewer marks are scoped to the current PR and credential.
  useEffect(() => {
    let cancelled = false;
    setViewed(null); setViewedError(false);
    if (viewedEnabled && port.getPullRequestViewedFiles) void port.getPullRequestViewedFiles(base).then((value) => { if (!cancelled) setViewed(value); }).catch(() => { if (!cancelled) setViewedError(true); });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, version, refreshTick, viewedEnabled]);
  // ratchet-allow react-effect-hooks -- v1 code tab loads commit metadata when the panel and capability are available.
  useEffect(() => {
    let cancelled = false;
    if (!port.supportsPullRequestTimeline?.() || !port.getPullRequestTimeline) { setActivity(null); return; }
    setActivityError(null);
    void port.getPullRequestTimeline(base).then((value) => { if (!cancelled) setActivity(value); }).catch((err: unknown) => { if (!cancelled) { setActivity(null); setActivityError(err instanceof Error ? err.message : t("pullRequestPanel.commitsLoadFailed")); } });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, version, activityRetry]);
  // ratchet-allow react-effect-hooks -- v1 diff query updates pages from the host and discards obsolete scope requests.
  useEffect(() => {
    let cancelled = false;
    setLoading(true); setError(null);
    const request: DiffInput = { ...base, ...(commit ? { commit } : {}), ...(cursor ? { cursor } : {}), ...(cursor && pages[0]?.revision ? { revision: pages[0].revision } : {}), ...(refreshTick || retry ? { refresh: true } : {}) };
    void (async () => {
      if (!port.getPullRequestDiff) throw new Error(t("pullRequestPanel.diffUnavailable"));
      let result = await port.getPullRequestDiff(request);
      // A helper cursor is bound to its original request's revision. Reissue the first page pinned
      // before using its cursor so every following page belongs to the same comparison.
      if (!cursor && result.revision && result.nextCursor) {
        const pinned = result.revision;
        result = await port.getPullRequestDiff({ ...request, revision: pinned });
        if (!result.revision || result.revision.baseSha !== pinned.baseSha || result.revision.headSha !== pinned.headSha) throw new Error(t("pullRequestPanel.diffChangedWhileLoading"));
      }
      if (cursor && pages[0]?.revision && (!result.revision || result.revision.baseSha !== pages[0].revision.baseSha || result.revision.headSha !== pages[0].revision.headSha)) throw new Error(t("pullRequestPanel.diffChangedWhileLoading"));
      if (!cancelled) setPages((old) => cursor ? [...old, result] : [result]);
    })().catch((err: unknown) => { if (!cancelled) setError(err instanceof Error ? err.message : t("pullRequestPanel.diffLoadFailed")); }).finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, commit, cursor, refreshTick, retry, version, generation]);
  const selectCommit = (oid: string | null) => { onSelectedCommitChange(oid); selectionGeneration.current++; setWithheld({}); setCommit(oid); setPages([]); setCursor(null); setGeneration((n) => n + 1); };
  const loadWithheld = (path: string) => {
    const revision = pages[0]?.revision;
    if (!port.getPullRequestDiff || (!commit && !revision)) return;
    const scope = selectionGeneration.current;
    setWithheld((old) => ({ ...old, [path]: { status: "loading" } }));
    void port.getPullRequestDiff({ ...base, path, ...(commit ? { commit } : {}), ...(revision && !commit ? { revision } : {}), refresh: true }).then((result) => {
      if (selectionGeneration.current !== scope) return;
      setWithheld((old) => ({ ...old, [path]: { status: result.patch.trim() ? "loaded" : "empty", result } }));
    }).catch(() => { if (selectionGeneration.current === scope) setWithheld((old) => ({ ...old, [path]: { status: "error" } })); });
  };
  // ratchet-allow react-effect-hooks -- v1 selects the commit named by a newly opened diff link.
  useEffect(() => {
    const anchor = parsePullRequestAnchor(revealUrl);
    if (anchor?.kind !== "diff" && anchor?.kind !== "code") return;
    const linkedCommit = pullRequestLinkCommit(revealUrl);
    if (linkedCommit !== commit) selectCommit(linkedCommit);
  }, [revealUrl]);
  const next = pages.at(-1)?.nextCursor ?? null;
  // Each page after the first consumed the preceding page's cursor. Pages reset with the
  // selected commit and revision, so a cycle of any length is bounded to this selection.
  const consumedCursors = new Set(pages.slice(0, -1).flatMap((page) => page.nextCursor ? [page.nextCursor] : []));
  const repeatedCursor = next !== null && consumedCursors.has(next);
  const paginationError = repeatedCursor
    ? t("pullRequestPanel.repeatedDiffCursor")
    : next && !commit && !pages[0]?.revision
      ? t("pullRequestPanel.diffMissingRevision")
      : null;
  if (error && !pages.length) return <div className="p-4 text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={() => setRetry((n) => n + 1)}>{t("status.action.retry")}</Button></div>;
  return <><PullRequestCodeTab key={commit ?? "all"} viewed={viewed} viewedError={viewedError} viewedPending={viewedPending} onViewedChange={viewedEnabled && viewedUncertainAt !== refreshTick && port.supportsPrMethod?.("pull_request_set_file_viewed") === true && port.setPrFileViewed ? toggleViewed : undefined} pages={pages} commits={activity?.commits ?? []} reviewThreads={activity?.reviewThreads ?? []} commit={commit} onSelectedCommitChange={selectCommit} loading={loading} error={error ?? paginationError} nextCursor={paginationError ? null : next} onLoadMore={() => { if (next && next !== cursor && !repeatedCursor && !loading) setCursor(next); }} onRetry={() => { if (paginationError) { selectionGeneration.current++; setWithheld({}); setPages([]); setCursor(null); } setRetry((n) => n + 1); }} revealExhausted={repeatedCursor} port={port} input={base} revealUrl={revealUrl} onRevealSettled={onRevealSettled} withheld={withheld} onLoadWithheld={loadWithheld} />{activityError ? <div className="px-4 py-2 text-xs text-destructive">{t("pullRequestPanel.commitsError", { error: activityError })} <Button size="xs" variant="outline" onClick={() => setActivityRetry((n) => n + 1)}>{t("pullRequestPanel.retryCommits")}</Button></div> : null}</>;
}
