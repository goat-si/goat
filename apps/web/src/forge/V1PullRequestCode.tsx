import { PrMergeProofBanner } from "./PrMergeProofBanner.tsx";
import { useWebT } from "../i18n/index";
// GOAT 2 data boundary for the lifted GOAT 1 PR Code tab.
import { useEffect, useRef, useState } from "react";
import { parsePullRequestAnchor, pullRequestLinkCommit } from "@goat2/client/pull-request-anchor";
import type { PullRequestActivity, PullRequestDiffResult, PullRequestRef } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { PullRequestCodeTab } from "../components/pullRequest/PullRequestCodeTab";
import type { ForgePort } from "./forgePort.ts";
import { localizeForgeError } from "./localizeForgeError.ts";
import type { useViewedFiles } from "./useViewedFiles.ts";

type DiffInput = Parameters<NonNullable<ForgePort["getPullRequestDiff"]>>[0];
export function V1PullRequestCode({ port, cwd, reference, threadId, version, refreshTick, initialCommit, onSelectedCommitChange, revealUrl, onRevealSettled, viewedEnabled, viewedState, localViewedKey }: { port: ForgePort; cwd: string; reference: PullRequestRef; threadId: string | null; version: number; refreshTick: number; initialCommit: string | null; onSelectedCommitChange: (oid: string | null) => void; revealUrl?: string | undefined; onRevealSettled?: ((url: string) => void) | undefined; viewedEnabled: boolean; viewedState: ReturnType<typeof useViewedFiles>; localViewedKey: string | null }) {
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
  // The read the shown pages came from. A newer first-page read (a new version, refresh, retry or commit) makes the
  // shown hazard verdict stale until it lands; loading further pages of the same read does not.
  const proofScope = `${version}\0${refreshTick}\0${retry}\0${commit ?? ""}\0${generation}`;
  const [pagesProofScope, setPagesProofScope] = useState<string | null>(null);
  const selectionGeneration = useRef(0);
  const base = { cwd, pullRequest: reference, ...(threadId ? { threadId } : {}) };
  // ratchet-allow react-effect-hooks -- v1 code tab loads commit metadata when the panel and capability are available.
  useEffect(() => {
    let cancelled = false;
    if (!port.supportsPullRequestTimeline?.() || !port.getPullRequestTimeline) { setActivity(null); return; }
    setActivityError(null);
    void port.getPullRequestTimeline(base).then((value) => { if (!cancelled) setActivity(value); }).catch((err: unknown) => { if (!cancelled) { setActivity(null); setActivityError(err instanceof Error ? localizeForgeError(err.message) : t("pullRequestPanel.commitsLoadFailed")); } });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, version, activityRetry]);
  // ratchet-allow react-effect-hooks -- v1 diff query updates pages from the host and discards obsolete scope requests.
  useEffect(() => {
    let cancelled = false;
    setLoading(true); setError(null);
    const requestScope = proofScope;
    const request: DiffInput = { ...base, mergeProof: true, ...(commit ? { commit } : {}), ...(cursor ? { cursor } : {}), ...(cursor && pages[0]?.revision ? { revision: pages[0].revision } : {}), ...(refreshTick || retry ? { refresh: true } : {}) };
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
      if (!cancelled) {
        setPages((old) => cursor ? [...old, result] : [result]);
        if (!cursor) setPagesProofScope(requestScope);
      }
    })().catch((err: unknown) => { if (!cancelled) setError(err instanceof Error ? localizeForgeError(err.message) : t("pullRequestPanel.diffLoadFailed")); }).finally(() => { if (!cancelled) setLoading(false); });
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
  if (error && !pages.length) return <><PrMergeProofBanner pages={pages} loading={loading} error /><div className="p-4 text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={() => setRetry((n) => n + 1)}>{t("status.action.retry")}</Button></div></>;
  return <div className="flex min-h-0 flex-1 flex-col"><PrMergeProofBanner pages={pages} loading={loading} stale={pagesProofScope !== proofScope} error={Boolean(error || paginationError)} /><PullRequestCodeTab key={`${commit ?? "all"}:${localViewedKey ?? ""}`} localViewedKey={commit === null ? localViewedKey : null} viewed={viewedState.viewed} viewedError={viewedState.viewedError} viewedPending={viewedState.viewedPending} onViewedChange={viewedEnabled && port.supportsPrMethod?.("pull_request_set_file_viewed") === true && port.setPrFileViewed ? viewedState.toggle : undefined} pages={pages} commits={activity?.commits ?? []} reviewThreads={activity?.reviewThreads ?? []} commit={commit} onSelectedCommitChange={selectCommit} loading={loading} error={error ?? paginationError} nextCursor={paginationError ? null : next} onLoadMore={() => { if (next && next !== cursor && !repeatedCursor && !loading) setCursor(next); }} onRetry={() => { if (paginationError) { selectionGeneration.current++; setWithheld({}); setPages([]); setCursor(null); } setRetry((n) => n + 1); }} revealExhausted={repeatedCursor} port={port} input={base} revealUrl={revealUrl} onRevealSettled={onRevealSettled} withheld={withheld} onLoadWithheld={loadWithheld} />{activityError ? <div className="px-4 py-2 text-xs text-destructive">{t("pullRequestPanel.commitsError", { error: activityError })} <Button size="xs" variant="outline" onClick={() => setActivityRetry((n) => n + 1)}>{t("pullRequestPanel.retryCommits")}</Button></div> : null}</div>;
}
