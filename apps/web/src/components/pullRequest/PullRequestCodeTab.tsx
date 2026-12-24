// Read-only adaptation of GOAT 1 PullRequestCodeTab.tsx:363-462,540-580,710-730,925-960,1309-1419.
import { useContext, useEffect, useRef, useState } from "react";
import * as Schema from "effect/Schema";
import { parsePullRequestAnchor, pullRequestDiffPathMatches, pullRequestLinkCommit } from "@goat2/shared/pullRequestAnchor";
import { isTestChangedFile } from "@goat2/shared/changedFileKind";
import { isWorkspaceImagePreviewPath } from "@goat2/shared/mediaPreview";
import { useLocalStorage } from "../../hooks/useLocalStorage";
import { useClientSettings, updateClientSettings } from "../../hooks/useSettings";
import { useHideTestFiles } from "../diffs/useHideTestFiles";
import { hasCutLines } from "@goat2/shared/diffCutLines";
import type { PullRequestCommit, PullRequestDiffResult, PullRequestRef } from "@goat2/contracts-rs";
import { useRenderedAppearance } from "../../hooks/useTheme";
import { createDiffFileContentsLoader } from "../../lib/diffFileContents";
import { buildFileDiffRenderKey, resolveDiffThemeName, resolveFileDiffPath, getRenderablePatch } from "../../lib/diffRendering";
import { PREFERRED_HIGHLIGHTER } from "../../lib/syntaxHighlighting";
import { DiffFileTree } from "../diffs/DiffFileTree";
import { diffFileTreeEntries } from "../diffs/diffFileTree.logic";
import { StyledDiffCodeView } from "../diffs/StyledDiffCodeView";
import type { CodeViewAnnotationArgs, CodeViewDiffItem } from "@pierre/diffs/react";
import type { CodeViewItem, SelectedLineRange } from "@pierre/diffs";
import { useCodeViewFileReveal } from "../diffs/useCodeViewFileReveal";
import { Button } from "../ui/button";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { DIFF_SURFACE_TOOLBAR_CLASS } from "../DiffPanelShell";
import { PilcrowIcon, Rows3Icon, Columns2Icon, TextWrapIcon, FolderTreeIcon, FlaskConicalIcon, ChevronsDownUpIcon, ChevronsUpDownIcon } from "../solar";
import { isFileDiffCollapsed, flipFileDiffFold, withFileDiffFold, getFileViewedRange, type DiffFoldOverride } from "./pullRequestDiff.logic";
import { PullRequestDiffCommitMenu } from "./PullRequestDiffCommitMenu";
import { diffModel, type DiffSlice } from "./pullRequestDiffModel";
import type { ForgePort } from "../../forge/forgePort";
import type { PullRequestReviewThread } from "@goat2/contracts";
import { fnv1a32 } from "../../lib/diffRendering";
import { resolveFileDiffPreviousPath } from "../../lib/diffRendering";
import { resolveDiffReviewAnchor } from "../../reviewCommentContext";
import { placedReviewThreadIds, reviewThreadsByPath } from "./pullRequestThreadsByPath";
import { PullRequestOrphanThreads } from "./PullRequestOrphanThreads";
import { ReviewThreadCard } from "./PullRequestReviewAnnotation";
import { PullRequestReviewContext } from "./PullRequestReviewContext";
import { PullRequestInlineDraft } from "./PullRequestInlineDraft";
import { PullRequestStaleReviewComments } from "./PullRequestStaleReviewComments";
import { PullRequestStaleInlineDraft } from "./PullRequestStaleInlineDraft";
import type { PendingReviewComment } from "./pullRequestReviewStore";
import type { ReviewMoveSource, WorkingReviewDraft } from "./pullRequestReviewStore";
import { sameReviewRevision } from "./pullRequestReviewStore";
import { useWebT, webT } from "../../i18n/index";
import "../../i18n/groups/prDetail";
import { useLocalViewedFiles } from "../../forge/localViewedFiles";

type ReviewGroup = { threads: ReadonlyArray<PullRequestReviewThread>; pending: ReadonlyArray<PendingReviewComment>; draft: boolean };
/** lib/diffRendering names why a patch shows raw in fixed English; every other reason stays as it is. */
function rawPatchReason(reason: string, t: ReturnType<typeof useWebT>): string {
  if (reason === "Unsupported diff format. Showing raw patch.") return t("prDetail.rawUnsupported");
  if (reason === "Failed to parse patch. Showing raw patch.") return t("prDetail.rawParseFailed");
  return reason;
}

export function PullRequestCodeTab({ pages, commits, reviewThreads, commit, onSelectedCommitChange, loading, error, nextCursor, onLoadMore, onRetry, port, input, withheld, onLoadWithheld, revealUrl, onRevealSettled, revealExhausted, viewed, viewedError, viewedPending, onViewedChange, localViewedKey }: {
  localViewedKey: string | null;
  viewed: Awaited<ReturnType<NonNullable<ForgePort["getPullRequestViewedFiles"]>>> | null; viewedError: boolean; viewedPending: boolean; onViewedChange: ((path: string, checked: boolean) => void) | undefined;
  revealUrl?: string | undefined; onRevealSettled?: ((url: string) => void) | undefined; revealExhausted?: boolean | undefined;
  pages: PullRequestDiffResult[]; commits: readonly PullRequestCommit[]; reviewThreads: ReadonlyArray<PullRequestReviewThread>; commit: string | null;
  onSelectedCommitChange: (oid: string | null) => void; loading: boolean; error: string | null; nextCursor: string | null;
  withheld: Record<string, { status: "loading" | "error" | "empty" | "loaded"; result?: PullRequestDiffResult }>; onLoadWithheld: (path: string) => void;
  onLoadMore: () => void; onRetry: () => void; port: ForgePort; input: { cwd: string; pullRequest: PullRequestRef; threadId?: string };
}) {
  const t = useWebT();
  const localViewed = useLocalViewedFiles(localViewedKey);
  const viewedByPath = new Map(viewed?.files.map((file) => [file.path, file.state]) ?? []);
  const lastViewedFile = useRef<string | null>(null);
  const shiftViewed = useRef(false);
  const [visibleCommitCount, setVisibleCommitCount] = useState(30);
  const review = useContext(PullRequestReviewContext);
  const [moving, setMoving] = useState<{ source: ReviewMoveSource; body: string } | null>(null);
  const [moveError, setMoveError] = useState<string | null>(null);
  const [selectedLines, setSelectedLines] = useState<{ id: string; range: SelectedLineRange } | null>(null);
  const settings = useClientSettings((value) => ({ diffLayout: value.diffLayout, wordWrap: value.wordWrap, diffFilesCollapsed: value.diffFilesCollapsed }));
  const [fileTreeOpen, setFileTreeOpen] = useLocalStorage("goat.pullRequestFileTreeOpen", true, Schema.Boolean);
  const [hideTestFiles, setHideTestFiles] = useHideTestFiles();
  const { wordWrap, diffLayout } = settings;
  const [sentinel, setSentinel] = useState<HTMLDivElement | null>(null);
  // ratchet-allow react-effect-hooks -- v1 observes the viewer footer and pages only while it is visible and the prior request has settled.
  useEffect(() => {
    if (!sentinel || !nextCursor || loading || error) return;
    const observer = new IntersectionObserver((observed) => { if (observed.some((entry) => entry.isIntersecting)) onLoadMore(); }, { rootMargin: "240px" });
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [sentinel, nextCursor, loading, error, onLoadMore]);
  const [ignoreWhitespace, setIgnoreWhitespace] = useState(false);
  const [foldOverride, setFoldOverride] = useState<DiffFoldOverride>(null);
  const [foldChoices, setFoldChoices] = useState<ReadonlyMap<string, boolean>>(new Map());
  const resolvedTheme = useRenderedAppearance();
  const scope = `${input.pullRequest.host}/${input.pullRequest.repository}#${input.pullRequest.number}:${commit ?? "all"}`;
  const reveal = useCodeViewFileReveal(scope);
  const slices: DiffSlice[] = pages.map((source, i) => ({ source, cursor: i ? pages[i - 1]?.nextCursor ?? null : null, patch: source.patch, truncated: source.truncated, nextCursor: source.nextCursor, omittedFileStats: source.omittedFileStats ?? [] }));
  const { parsedSlices, loadedFiles: pagedFiles } = diffModel(slices, `pull-request:${scope}:${resolvedTheme}:${ignoreWhitespace}`, ignoreWhitespace);
  const loadedFiles = pagedFiles.map((file) => {
    const path = resolveFileDiffPath(file);
    const result = withheld[path]?.result;
    if (!result || file.hunks.length > 0) return file;
    const parsed = getRenderablePatch(result.patch, `${scope}:${path}`, { compactPartialHunkOffsets: true });
    const replacement = parsed?.kind === "files" && parsed.files.length === 1 ? parsed.files[0] : undefined;
    return replacement && replacement.hunks.length > 0 && resolveFileDiffPath(replacement) === path && replacement.prevName === file.prevName ? replacement : file;
  });
  const anchor = parsePullRequestAnchor(revealUrl);
  const pendingFile = anchor?.kind === "diff" ? loadedFiles.find((file) => pullRequestDiffPathMatches(anchor.digest, resolveFileDiffPath(file))) : undefined;
  const [revealedPath, setRevealedPath] = useState<string | null>(null);
  const pendingPath = pendingFile ? resolveFileDiffPath(pendingFile) : null;
  const files = hideTestFiles ? loadedFiles.filter((file) => { const path = resolveFileDiffPath(file); return path === pendingPath || path === revealedPath || !isTestChangedFile(path); }) : loadedFiles;
  if (localViewedKey) for (const file of files) { const path = resolveFileDiffPath(file); viewedByPath.set(path, localViewed.paths.includes(path) ? "viewed" : "unviewed"); }
  const testFileCount = loadedFiles.length - loadedFiles.filter((file) => !isTestChangedFile(resolveFileDiffPath(file))).length;
  const imageFiles = files.filter((file) => file.hunks.length === 0 && file.type !== "deleted" && isWorkspaceImagePreviewPath(resolveFileDiffPath(file)));
  const entries = diffFileTreeEntries(files);
  const threadsByPath = reviewThreadsByPath(reviewThreads);
  const placedThreadIds = placedReviewThreadIds(files, threadsByPath, commit);
  const [orphansOpen, setOrphansOpen] = useState(false);
  const currentRevision = pages[0]?.revision;
  const canStartDraft = commit === null && !!review?.canInline && !!review.revision && !!currentRevision && sameReviewRevision(review.revision, currentRevision);
  const draft = review?.working ?? review?.staleWorking[0] ?? null;
  const draftStale = draft !== null && (!canStartDraft || !review?.revision || !sameReviewRevision(draft.sourceRevision, review.revision));
  const draftFileKey = draft ? files.find((file) => resolveFileDiffPath(file) === draft.path && (!draft.oldPath || resolveFileDiffPreviousPath(file) === draft.oldPath)) : undefined;
  const items: CodeViewDiffItem<ReviewGroup>[] = files.map((fileDiff) => {
    const id = buildFileDiffRenderKey(fileDiff);
    const groups = new Map<string, { side: "deletions" | "additions"; lineNumber: number; metadata: { threads: PullRequestReviewThread[]; pending: PendingReviewComment[]; draft: boolean } }>();
    const groupAt = (side: "deletions" | "additions", lineNumber: number) => { const key = `${side}:${lineNumber}`; const group = groups.get(key) ?? { side, lineNumber, metadata: { threads: [], pending: [], draft: false } }; groups.set(key, group); return group; };
    for (const thread of threadsByPath.get(resolveFileDiffPath(fileDiff)) ?? []) {
      if (thread.line === null || !placedThreadIds.has(thread.id)) continue;
      groupAt(thread.side === "left" ? "deletions" : "additions", thread.line).metadata.threads.push(thread);
    }
    for (const comment of review?.comments ?? []) {
      if (comment.path !== resolveFileDiffPath(fileDiff) || commit !== null) continue;
      const position = comment.position, side = position.kind === "deleted" || (position.kind === "context" && position.side === "left") ? "deletions" : "additions", line = position.kind === "deleted" ? position.oldLine : position.kind === "added" ? position.newLine : side === "deletions" ? position.oldLine : position.newLine;
      groupAt(side, line).metadata.pending.push(comment);
    }
    if (draftFileKey && buildFileDiffRenderKey(draftFileKey) === id && draft && !draftStale) { const position = draft.position, side = position.kind === "deleted" || (position.kind === "context" && position.side === "left") ? "deletions" : "additions", line = position.kind === "deleted" ? position.oldLine : position.kind === "added" ? position.newLine : side === "deletions" ? position.oldLine : position.newLine; groupAt(side, line).metadata.draft = true; }
    const annotations = [...groups.values()];
    const collapsed = isFileDiffCollapsed(id, foldOverride ?? (settings.diffFilesCollapsed ? "folded" : "expanded"), foldChoices, foldOverride === null && viewedByPath.get(resolveFileDiffPath(fileDiff)) === "viewed");
    return { id, type: "diff" as const, fileDiff, annotations, collapsed, version: fnv1a32(`${collapsed}:${viewedPending}:${!!onViewedChange}:${viewedByPath.get(resolveFileDiffPath(fileDiff)) ?? "unknown"}:${fileDiff.cacheKey}:${JSON.stringify(annotations)}`) };
  });
  const allFilesCollapsed = items.length > 0 && items.every((item) => item.collapsed);
  // The host contents frame is safe only when it names an immutable commit.
  const immutableCommit = commit !== null && /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(commit);
  const canExpandContext = immutableCommit && port.supportsPullRequestDiffFileContents?.() === true && Boolean(port.getPullRequestDiffFileContents);
  const [linkNotice, setLinkNotice] = useState<string | null>(null);
  const handledLink = useRef<string | null>(null);
  // ratchet-allow react-effect-hooks -- v1 pages and scrolls the virtual viewer to a requested PR diff link.
  useEffect(() => {
    if (!revealUrl || anchor?.kind !== "diff") { handledLink.current = null; return; }
    const linkCommit = pullRequestLinkCommit(revealUrl);
    if (linkCommit !== commit) return;
    if (handledLink.current === revealUrl || loading || (error && !revealExhausted)) return;
    const item = pendingPath ? items.find((entry) => resolveFileDiffPath(entry.fileDiff) === pendingPath) : undefined;
    if (!item) {
      if (nextCursor) onLoadMore();
      else if (pages.length) { handledLink.current = revealUrl; setLinkNotice(webT("prDetail.linkedFileMissing")); onRevealSettled?.(revealUrl); }
      return;
    }
    handledLink.current = revealUrl;
    setRevealedPath(pendingPath);
    setFoldChoices((choices) => withFileDiffFold(choices, item.id, false));
    const range = anchor.range;
    const withheldPatch = pendingPath ? withheld[pendingPath]?.result?.patch : undefined;
    const shortened = (withheldPatch !== undefined && hasCutLines(withheldPatch)) || pages.some((page) => hasCutLines(page.patch));
    const canRevealRange = range !== null && canExpandContext && !shortened;
    setLinkNotice(range && !canRevealRange ? webT("prDetail.linkedLineUnavailable") : null);
    reveal.request(item.id, range && canRevealRange ? { start: range.start, end: range.end, side: range.side === "left" ? "deletions" : "additions", endSide: range.endSide === "left" ? "deletions" : "additions" } : undefined);
    onRevealSettled?.(revealUrl);
  }, [revealUrl, pendingPath, nextCursor, loading, error, commit, pages.length, onLoadMore, onRevealSettled, revealExhausted]);
  // Aggregate PR comparisons have no revision-pinned contents frame: hunk matching alone cannot
  // detect changes outside the hunk. Only immutable single-commit reads may expand context.
  const loadDiffFiles = canExpandContext && port.getPullRequestDiffFileContents
    ? createDiffFileContentsLoader(async (file) => {
        if (!port.getPullRequestDiffFileContents) throw new Error("File contents unavailable.");
        return port.getPullRequestDiffFileContents({ ...input, ...(commit ? { commit } : {}), ...(pages[0]?.revision ? { cacheRevision: pages[0].revision } : {}), ...file });
      }, scope)
    : undefined;
  const beginComment = (range: SelectedLineRange | null, context: { item: CodeViewItem<ReviewGroup> }) => {
    if (!range || !canStartDraft || (draft && !moving) || review?.pending || !currentRevision || context.item.type !== "diff") return;
    const file = files.find((candidate) => buildFileDiffRenderKey(candidate) === context.item.id);
    if (!file) return;
    const path = resolveFileDiffPath(file), previous = resolveFileDiffPreviousPath(file);
    const sourceFile = parsedSlices.flatMap((slice) => slice?.kind === "files" ? slice.sourceFiles : []).find((candidate) => resolveFileDiffPath(candidate) === path);
    const anchor = (sourceFile && resolveDiffReviewAnchor(sourceFile, range, review?.canRange === true)) ?? resolveDiffReviewAnchor(file, range, review?.canRange === true);
    if (!anchor || !path || !previous) return;
    review?.setWorking(currentRevision, { path, ...(previous === path ? {} : { oldPath: previous }), ...anchor, body: moving?.body ?? "", sourceRevision: currentRevision, ...(moving ? { moveSource: moving.source } : {}) });
    setMoving(null); setMoveError(null);
  };
  const options = { diffStyle: diffLayout === "split" ? "split" as const : "unified" as const, lineDiffType: "none" as const, overflow: wordWrap ? "wrap" as const : "scroll" as const, theme: resolveDiffThemeName(resolvedTheme), preferredHighlighter: PREFERRED_HIGHLIGHTER, themeType: resolvedTheme, stickyHeaders: true, enableGutterUtility: canStartDraft && (!draft || !!moving) && !review?.pending, enableLineSelection: canStartDraft && (!draft || !!moving) && !review?.pending && review?.canRange === true, onGutterUtilityClick: beginComment, onLineSelectionEnd: beginComment, ...(loadDiffFiles ? { loadDiffFiles: (file: Parameters<typeof loadDiffFiles>[0]) => {
    const patch = withheld[resolveFileDiffPath(file)]?.result?.patch;
    return patch && hasCutLines(patch) ? Promise.reject(new Error("Unchanged lines are unavailable in a file with shortened lines.")) : loadDiffFiles(file);
  } } : {}), onPostRender: reveal.flush };
  const omitted = pages.flatMap((page) => page.omittedFileStats ?? []);
  return (
    <div className="flex h-full min-h-0 flex-1 flex-col">
      <div data-glass-layer className={DIFF_SURFACE_TOOLBAR_CLASS}>
        <PullRequestDiffCommitMenu commits={commits} commit={commit} visibleCommitCount={visibleCommitCount} onSelectedCommitChange={onSelectedCommitChange} onShowMore={() => setVisibleCommitCount((count) => count + 30)} />
        <span className="min-w-0 flex-1 text-xs">{t(files.length === 1 ? "files.countOne" : "settings.memory.history.filesOther", { count: files.length })}{nextCursor ? "+" : ""}{hideTestFiles && testFileCount ? ` · ${t(testFileCount === 1 ? "changes.panel.testHiddenOne" : "changes.panel.testHiddenOther", { count: testFileCount })}` : ""}{viewed ? ` · ${t("pullRequestPanel.viewedCount", { count: viewed.files.filter((f) => f.state === "viewed").length, total: viewed.files.length })}` : localViewedKey ? ` · ${t("pullRequestPanel.viewedCount", { count: [...viewedByPath.values()].filter((state) => state === "viewed").length, total: viewedByPath.size })}` : ""}</span>
        <div className="flex shrink-0 items-center gap-1">
          <Tooltip><TooltipTrigger render={<Toggle aria-label={t(ignoreWhitespace ? "changes.panel.whitespaceShow" : "changes.panel.whitespaceHide")} variant="ghost" size="sm" pressed={ignoreWhitespace} onPressedChange={(pressed) => setIgnoreWhitespace(Boolean(pressed))} />}><PilcrowIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{t(ignoreWhitespace ? "changes.panel.whitespaceShow" : "changes.panel.whitespaceHide")}</TooltipPopup></Tooltip>
          <ToggleGroup aria-label={t("prDetail.diffLayout")} className="shrink-0" variant="segmented" value={[diffLayout]} onValueChange={(value) => { const next = value[0]; if (next === "stacked" || next === "split") void updateClientSettings({ diffLayout: next }); }}><Toggle aria-label={t("prDetail.diffStacked")} value="stacked"><Rows3Icon className="size-3.5" /></Toggle><Toggle aria-label={t("prDetail.diffSplit")} value="split"><Columns2Icon className="size-3.5" /></Toggle></ToggleGroup>
          <Tooltip><TooltipTrigger render={<Toggle aria-label={t(wordWrap ? "changes.panel.wrapOffAria" : "changes.panel.wrapOnAria")} variant="ghost" size="sm" pressed={wordWrap} onPressedChange={(pressed) => void updateClientSettings({ wordWrap: Boolean(pressed) })} />}><TextWrapIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{t(wordWrap ? "changes.panel.wrapOff" : "changes.panel.wrapOn")}</TooltipPopup></Tooltip>
          {items.length ? <Tooltip><TooltipTrigger render={<Button type="button" size="icon-sm" variant="ghost" aria-label={t(allFilesCollapsed ? "prDetail.expandFiles" : "prDetail.collapseFiles")} onClick={() => { setFoldOverride(allFilesCollapsed ? "expanded" : "folded"); setFoldChoices(new Map()); void updateClientSettings({ diffFilesCollapsed: !allFilesCollapsed }); }} />}>{allFilesCollapsed ? <ChevronsUpDownIcon className="size-3.5" /> : <ChevronsDownUpIcon className="size-3.5" />}</TooltipTrigger><TooltipPopup side="top">{t(allFilesCollapsed ? "prDetail.expandFiles" : "prDetail.collapseFiles")}</TooltipPopup></Tooltip> : null}
          {testFileCount > 0 ? <Tooltip><TooltipTrigger render={<Toggle aria-label={t("changes.panel.testHide")} variant="ghost" size="sm" pressed={hideTestFiles} onPressedChange={(pressed) => setHideTestFiles(Boolean(pressed))} />}><FlaskConicalIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{t(hideTestFiles ? "changes.panel.showTests" : "changes.panel.testHide")}</TooltipPopup></Tooltip> : null}
          {items.length ? <Tooltip><TooltipTrigger render={<Toggle aria-label={t(fileTreeOpen ? "changes.panel.treeHide" : "changes.panel.treeShow")} variant="ghost" size="sm" pressed={fileTreeOpen} onPressedChange={(pressed) => setFileTreeOpen(Boolean(pressed))} />}><FolderTreeIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{t(fileTreeOpen ? "changes.panel.treeHide" : "changes.panel.treeShow")}</TooltipPopup></Tooltip> : null}
        </div>
      </div>
      {viewed?.truncated ? <p role="status" className="px-4 py-2 text-xs">{t("pullRequestPanel.viewedTruncated")}</p> : null}
      {viewedError ? <p role="alert" className="px-4 py-2 text-xs text-destructive">{t("pullRequestPanel.viewedLoadFailed")}</p> : null}
      {pages.some((page) => page.truncated) || omitted.length ? <div className="border-b px-4 py-2 text-xs text-muted-foreground">{t("prDetail.diffWithheld")}{omitted.map((file) => {
        const requestedStatus = withheld[file.path]?.status ?? "idle";
        const status = requestedStatus === "loaded" && !loadedFiles.some((entry) => resolveFileDiffPath(entry) === file.path && entry.hunks.length > 0) ? "empty" : requestedStatus;
        const readable = pages[0]?.withheldFilesReadable === true && (commit !== null || pages[0]?.revision !== undefined);
        return <div key={file.path} className="flex items-center gap-2 py-1"><span>{file.path} +{file.additions} −{file.deletions}</span><span role="status">{t(status === "loading" ? "prDetail.loadingDiff" : status === "error" ? "prDetail.fileDiffError" : status === "empty" ? "prDetail.fileDiffEmpty" : status === "loaded" ? "prDetail.fileDiffLoaded" : "prDetail.fileDiffTooLarge")}</span>{readable && (status === "idle" || status === "error") ? <Button size="xs" variant="outline" onClick={() => onLoadWithheld(file.path)}>{t(status === "error" ? "status.action.retry" : "prDetail.loadFileDiff")}</Button> : null}</div>;
      })}</div> : null}
      {imageFiles.map((file) => <p key={resolveFileDiffPath(file)} role="status" className="border-b px-4 py-2 text-xs text-muted-foreground">{t("prDetail.imagePreviewUnavailable", { path: resolveFileDiffPath(file) })}</p>)}
      {linkNotice ? <p role="status" className="border-b px-4 py-2 text-xs text-muted-foreground">{linkNotice}</p> : null}
      {review ? <PullRequestStaleReviewComments comments={review.stale} moving={moving?.source.kind === "comment"} canMove={canStartDraft && !draft && !review.pending} onMove={(comment) => { setSelectedLines(null); setMoveError(null); setMoving({ source: { kind: "comment", revision: comment.sourceRevision, id: comment.id, signature: JSON.stringify(comment) }, body: comment.body }); }} onCancel={() => setMoving(null)} /> : null}
      {review && !review.working ? review.staleWorking.map((work: WorkingReviewDraft) => <PullRequestStaleInlineDraft key={`${work.sourceRevision.baseSha}:${work.sourceRevision.headSha}`} text={work.body} reanchoring={moving?.source.kind === "working" && moving.source.signature === JSON.stringify(work)} canReanchor={canStartDraft && !review.pending && !moving} onReanchor={() => { setSelectedLines(null); setMoveError(null); setMoving({ source: { kind: "working", revision: work.sourceRevision, signature: JSON.stringify(work) }, body: work.body }); }} onDiscard={() => { setMoving(null); review.setWorking(work.sourceRevision, null); }} />) : null}
      {moveError ? <p role="alert" className="border-b px-4 py-2 text-xs text-destructive">{moveError}</p> : null}
      {commit === null && items.length > 0 ? <p role="status" className="border-b px-4 py-2 text-xs text-muted-foreground">{t("prDetail.contextUnavailable")}</p> : null}
      {error ? <div className="px-4 py-2 text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={onRetry}>{t("status.action.retry")}</Button></div> : null}
      {loading && !pages.length ? <p role="status" className="px-4 py-5 text-xs">{t("prDetail.loadingDiffDots")}</p> : null}
      <PullRequestOrphanThreads threads={reviewThreads} placedThreadIds={placedThreadIds} allPagesLoaded={nextCursor === null} open={orphansOpen} onOpenChange={setOrphansOpen} renderThreadCard={(thread) => <ReviewThreadCard thread={thread} cwd={input.cwd} />} />
      {!loading && pages.length > 0 && !items.length && !nextCursor ? (
        hideTestFiles && testFileCount ? <div className="flex flex-wrap items-center gap-2 px-4 py-5 text-sm text-muted-foreground"><p>{t(testFileCount === 1 ? "changes.panel.testHiddenOne" : "changes.panel.testHiddenOther", { count: testFileCount })}</p><Button size="xs" variant="link" onClick={() => setHideTestFiles(false)}>{t("changes.panel.showTests")}</Button></div>
          : <p className="px-4 py-5 text-sm text-muted-foreground">{t(commit === null ? "prDetail.noFileChanges" : "prDetail.noCommitFileChanges")}</p>
      ) : null}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <div className="relative min-h-0 min-w-0 flex-1" onClickCapture={(event) => {
          for (const node of event.nativeEvent.composedPath()) {
            if (!(node instanceof HTMLElement)) continue;
            if (node instanceof HTMLButtonElement || node instanceof HTMLAnchorElement || node.hasAttribute("data-viewed-toggle")) return;
            if (node.hasAttribute("data-diffs-header")) {
              const path = node.querySelector("[data-title]")?.textContent?.trim();
              const item = items.find((candidate) => resolveFileDiffPath(candidate.fileDiff) === path);
              if (item) setFoldChoices((choices) => flipFileDiffFold(choices, item.id, foldOverride ?? (settings.diffFilesCollapsed ? "folded" : "expanded"), foldOverride === null && viewedByPath.get(resolveFileDiffPath(item.fileDiff)) === "viewed"));
              return;
            }
          }
        }}><StyledDiffCodeView<ReviewGroup> className="@container h-full overflow-auto [scrollbar-gutter:stable]" viewerRef={reveal.attach} items={items} selectedLines={selectedLines} onSelectedLinesChange={setSelectedLines} options={options} renderHeaderMetadata={(item) => { if (item.type !== "diff") return null; const path = resolveFileDiffPath(item.fileDiff), state = viewedByPath.get(path); if (!state) return null; return <label data-viewed-toggle className="flex items-center gap-1 text-xs"><input type="checkbox" className="accent-current" disabled={(!onViewedChange && !localViewedKey) || viewedPending} checked={state === "viewed"} onClick={(event) => { shiftViewed.current = event.shiftKey; }} onChange={(event) => { const checked = event.target.checked; if (!localViewedKey) { onViewedChange?.(path, checked); return; } const range = getFileViewedRange(items.map((entry) => ({ fileKey: entry.id, path: resolveFileDiffPath(entry.fileDiff) })), item.id, shiftViewed.current ? lastViewedFile.current : null); lastViewedFile.current = item.id; shiftViewed.current = false; localViewed.update(range.map((file) => file.path), checked); setFoldChoices((choices) => range.reduce((next, file) => withFileDiffFold(next, file.fileKey, checked), choices)); }} aria-label={t("pullRequestPanel.viewedFile", { path })} /><span>{state === "dismissed" ? t("pullRequestPanel.changedSinceViewed") : t("pullRequestPanel.viewed")}</span></label>; }} renderAnnotation={(...[annotation]: CodeViewAnnotationArgs<ReviewGroup>) => <div className="py-1 font-sans text-foreground">{annotation.metadata.threads.map((thread) => <ReviewThreadCard key={thread.id} thread={thread} cwd={input.cwd} />)}{annotation.metadata.pending.filter((comment) => comment.id !== draft?.editingId).map((comment) => <div key={comment.id} className="mx-3 my-2 rounded-xl border border-dashed border-border/70 bg-background p-3 text-sm"><p className="text-xs text-muted-foreground">{t("prDetail.pendingComment")}</p><p className="mt-2 whitespace-pre-wrap">{comment.body}</p><Button size="xs" variant="ghost" disabled={!!draft} onClick={() => review?.setWorking(comment.sourceRevision, { path: comment.path, ...(comment.oldPath ? { oldPath: comment.oldPath } : {}), position: comment.position, ...(comment.startPosition ? { startPosition: comment.startPosition } : {}), sourceRevision: comment.sourceRevision, editingId: comment.id, body: comment.body })}>{t("prDetail.editPendingComment")}</Button><Button size="xs" variant="ghost" onClick={() => review?.remove(comment)}>{t("prDetail.discardComment")}</Button></div>)}{annotation.metadata.draft && draft ? <PullRequestInlineDraft path={draft.path} line={annotation.lineNumber} text={draft.body} onTextChange={(body) => review?.setWorking(draft.sourceRevision, { ...draft, body })} editing={!!draft.editingId} moving={draft.moveSource?.kind === "comment"} stale={draftStale} onCancel={() => review?.setWorking(draft.sourceRevision, null)} onComment={(body) => { if (!review || draftStale) return; if (draft.moveSource) { if (!review.move(draft, body)) { setMoveError(webT("prDetail.moveConflict")); return; } } else { const existing = review.comments.find((comment) => comment.id === draft.editingId); if (existing) review.edit(existing, body); else if ((!draft.editingId || body !== draft.submittedBody) && !review.add({ path: draft.path, ...(draft.oldPath ? { oldPath: draft.oldPath } : {}), position: draft.position, ...(draft.startPosition ? { startPosition: draft.startPosition } : {}), body })) return; review.setWorking(draft.sourceRevision, null); } }} /> : null}</div>} renderCodeViewFooter={() => nextCursor ? <div ref={setSentinel} data-pr-diff-page-sentinel="" className="h-5" /> : null} /></div>
        {fileTreeOpen ? <aside className="flex w-[min(20rem,40%)] min-w-48 shrink-0 border-l border-border/60"><DiffFileTree ariaLabel={t("prDetail.fileTree", { number: input.pullRequest.number })} entries={entries} onSelectFile={(path) => { const item = items.find((candidate) => resolveFileDiffPath(candidate.fileDiff) === path); if (item) { setFoldChoices((choices) => withFileDiffFold(choices, item.id, false)); reveal.request(item.id); } }} /></aside> : null}
      </div>
      {nextCursor ? <div className="shrink-0 border-t border-border/60 p-2"><Button type="button" size="xs" variant="outline" className="w-full" disabled={loading} onClick={error ? onRetry : onLoadMore}>{t(error ? "status.action.retry" : loading ? "prDetail.loadingMoreFiles" : "prDetail.loadMoreFiles")}</Button></div> : null}
      {parsedSlices.map((parsed, index) => parsed?.kind === "raw" ? <pre key={index} className="max-h-48 overflow-auto whitespace-pre-wrap p-3 text-xs">{rawPatchReason(parsed.reason, t)}{"\n"}{parsed.text}</pre> : null)}
    </div>
  );
}
