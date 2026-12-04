// Read-only adaptation of GOAT 1 PullRequestCodeTab.tsx:363-462,540-580,710-730,925-960,1309-1419.
import { useState } from "react";
import { hasCutLines } from "@goat/shared/diffCutLines";
import type { PullRequestCommit, PullRequestDiffResult, PullRequestRef } from "@goat2/contracts-rs";
import { useRenderedAppearance } from "../../hooks/useTheme";
import { createDiffFileContentsLoader } from "../../lib/diffFileContents";
import { buildFileDiffRenderKey, resolveDiffThemeName, resolveFileDiffPath, getRenderablePatch } from "../../lib/diffRendering";
import { PREFERRED_HIGHLIGHTER } from "../../lib/syntaxHighlighting";
import { DiffFileTree } from "../diffs/DiffFileTree";
import { diffFileTreeEntries } from "../diffs/diffFileTree.logic";
import { StyledDiffCodeView } from "../diffs/StyledDiffCodeView";
import { useCodeViewFileReveal } from "../diffs/useCodeViewFileReveal";
import { Button } from "../ui/button";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { DIFF_SURFACE_TOOLBAR_CLASS } from "../DiffPanelShell";
import { PilcrowIcon, Rows3Icon, Columns2Icon, TextWrapIcon, FolderTreeIcon, ChevronsDownUpIcon, ChevronsUpDownIcon } from "../solar";
import { isFileDiffCollapsed, flipFileDiffFold, withFileDiffFold, type DiffFoldOverride } from "./pullRequestDiff.logic";
import { PullRequestDiffCommitMenu } from "./PullRequestDiffCommitMenu";
import { diffModel, type DiffSlice } from "./pullRequestDiffModel";
import type { ForgePort } from "../../seam/goat2/forge/forgePort";

export function PullRequestCodeTab({ pages, commits, commit, onSelectedCommitChange, loading, error, nextCursor, onLoadMore, onRetry, port, input, withheld, onLoadWithheld }: {
  pages: PullRequestDiffResult[]; commits: readonly PullRequestCommit[]; commit: string | null;
  onSelectedCommitChange: (oid: string | null) => void; loading: boolean; error: string | null; nextCursor: string | null;
  withheld: Record<string, { status: "loading" | "error" | "empty" | "loaded"; result?: PullRequestDiffResult }>; onLoadWithheld: (path: string) => void;
  onLoadMore: () => void; onRetry: () => void; port: ForgePort; input: { cwd: string; pullRequest: PullRequestRef; threadId?: string };
}) {
  const [visibleCommitCount, setVisibleCommitCount] = useState(30);
  const [fileTreeOpen, setFileTreeOpen] = useState(true);
  const [wordWrap, setWordWrap] = useState(false);
  const [diffLayout, setDiffLayout] = useState<"stacked" | "split">("stacked");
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
  const entries = diffFileTreeEntries(loadedFiles);
  const items = loadedFiles.map((fileDiff) => {
    const id = buildFileDiffRenderKey(fileDiff);
    return { id, type: "diff" as const, fileDiff, collapsed: isFileDiffCollapsed(id, foldOverride, foldChoices) };
  });
  const allFilesCollapsed = items.length > 0 && items.every((item) => item.collapsed);
  // Aggregate PR comparisons have no revision-pinned contents frame: hunk matching alone cannot
  // detect changes outside the hunk. Only immutable single-commit reads may expand context.
  const immutableCommit = commit !== null && /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(commit);
  const loadDiffFiles = immutableCommit && port.supportsPullRequestDiffFileContents?.() && port.getPullRequestDiffFileContents
    ? createDiffFileContentsLoader(async (file) => {
        if (!port.getPullRequestDiffFileContents) throw new Error("File contents unavailable.");
        return port.getPullRequestDiffFileContents({ ...input, ...(commit ? { commit } : {}), ...(pages[0]?.revision ? { cacheRevision: pages[0].revision } : {}), ...file });
      }, scope)
    : undefined;
  const options = { diffStyle: diffLayout === "split" ? "split" as const : "unified" as const, lineDiffType: "none" as const, overflow: wordWrap ? "wrap" as const : "scroll" as const, theme: resolveDiffThemeName(resolvedTheme), preferredHighlighter: PREFERRED_HIGHLIGHTER, themeType: resolvedTheme, stickyHeaders: true, ...(loadDiffFiles ? { loadDiffFiles: (file: Parameters<typeof loadDiffFiles>[0]) => {
    const patch = withheld[resolveFileDiffPath(file)]?.result?.patch;
    return patch && hasCutLines(patch) ? Promise.reject(new Error("Unchanged lines are unavailable in a file with shortened lines.")) : loadDiffFiles(file);
  } } : {}), onPostRender: reveal.flush };
  const omitted = pages.flatMap((page) => page.omittedFileStats ?? []);
  return (
    <div className="flex h-full min-h-0 flex-1 flex-col">
      <div data-glass-layer className={DIFF_SURFACE_TOOLBAR_CLASS}>
        <PullRequestDiffCommitMenu commits={commits} commit={commit} visibleCommitCount={visibleCommitCount} onSelectedCommitChange={onSelectedCommitChange} onShowMore={() => setVisibleCommitCount((count) => count + 30)} />
        <span className="min-w-0 flex-1 text-xs">{loadedFiles.length} {loadedFiles.length === 1 ? "file" : "files"}{nextCursor ? "+" : ""}</span>
        <div className="flex shrink-0 items-center gap-1">
          <Tooltip><TooltipTrigger render={<Toggle aria-label={ignoreWhitespace ? "Show whitespace changes" : "Hide whitespace changes"} variant="ghost" size="sm" pressed={ignoreWhitespace} onPressedChange={(pressed) => setIgnoreWhitespace(Boolean(pressed))} />}><PilcrowIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{ignoreWhitespace ? "Show whitespace changes" : "Hide whitespace changes"}</TooltipPopup></Tooltip>
          <ToggleGroup aria-label="Diff layout" className="shrink-0" variant="segmented" value={[diffLayout]} onValueChange={(value) => { const next = value[0]; if (next === "stacked" || next === "split") setDiffLayout(next); }}><Toggle aria-label="Stacked diff view" value="stacked"><Rows3Icon className="size-3.5" /></Toggle><Toggle aria-label="Split diff view" value="split"><Columns2Icon className="size-3.5" /></Toggle></ToggleGroup>
          <Tooltip><TooltipTrigger render={<Toggle aria-label={wordWrap ? "Disable diff line wrapping" : "Enable diff line wrapping"} variant="ghost" size="sm" pressed={wordWrap} onPressedChange={(pressed) => setWordWrap(Boolean(pressed))} />}><TextWrapIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{wordWrap ? "Disable line wrapping" : "Enable line wrapping"}</TooltipPopup></Tooltip>
          {items.length ? <Tooltip><TooltipTrigger render={<Button type="button" size="icon-sm" variant="ghost" aria-label={allFilesCollapsed ? "Expand all files" : "Collapse all files"} onClick={() => { setFoldOverride(allFilesCollapsed ? "expanded" : "folded"); setFoldChoices(new Map()); }} />}>{allFilesCollapsed ? <ChevronsUpDownIcon className="size-3.5" /> : <ChevronsDownUpIcon className="size-3.5" />}</TooltipTrigger><TooltipPopup side="top">{allFilesCollapsed ? "Expand all files" : "Collapse all files"}</TooltipPopup></Tooltip> : null}
          {items.length ? <Tooltip><TooltipTrigger render={<Toggle aria-label={fileTreeOpen ? "Hide file tree" : "Show file tree"} variant="ghost" size="sm" pressed={fileTreeOpen} onPressedChange={(pressed) => setFileTreeOpen(Boolean(pressed))} />}><FolderTreeIcon className="size-3.5" /></TooltipTrigger><TooltipPopup side="top">{fileTreeOpen ? "Hide file tree" : "Show file tree"}</TooltipPopup></Tooltip> : null}
        </div>
      </div>
      {pages.some((page) => page.truncated) || omitted.length ? <div className="border-b px-4 py-2 text-xs text-muted-foreground">The host withheld part of this diff: a binary file, or a change too large to inline.{omitted.map((file) => {
        const requestedStatus = withheld[file.path]?.status ?? "idle";
        const status = requestedStatus === "loaded" && !loadedFiles.some((entry) => resolveFileDiffPath(entry) === file.path && entry.hunks.length > 0) ? "empty" : requestedStatus;
        const readable = pages[0]?.withheldFilesReadable === true && (commit !== null || pages[0]?.revision !== undefined);
        return <div key={file.path} className="flex items-center gap-2 py-1"><span>{file.path} +{file.additions} −{file.deletions}</span><span role="status">{status === "loading" ? "Loading diff…" : status === "error" ? "This file’s diff could not be loaded." : status === "empty" ? "No text diff is available for this file." : status === "loaded" ? "File diff loaded" : "This file’s diff is too large to display."}</span>{readable && (status === "idle" || status === "error") ? <Button size="xs" variant="outline" onClick={() => onLoadWithheld(file.path)}>{status === "error" ? "Retry" : "Load file diff"}</Button> : null}</div>;
      })}</div> : null}
      {commit === null && items.length > 0 ? <p role="status" className="border-b px-4 py-2 text-xs text-muted-foreground">Unchanged context is unavailable for the complete pull request diff.</p> : null}
      {error ? <div className="px-4 py-2 text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={onRetry}>Retry</Button></div> : null}
      {loading && !pages.length ? <p role="status" className="px-4 py-5 text-xs">Loading diff...</p> : null}
      {!loading && pages.length > 0 && !items.length && !nextCursor ? <p className="px-4 py-5 text-sm text-muted-foreground">{commit === null ? "This pull request has no file changes." : "This commit has no file changes."}</p> : null}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <div className="relative min-h-0 min-w-0 flex-1" onClickCapture={(event) => {
          for (const node of event.nativeEvent.composedPath()) {
            if (!(node instanceof HTMLElement)) continue;
            if (node instanceof HTMLButtonElement || node instanceof HTMLAnchorElement) return;
            if (node.hasAttribute("data-diffs-header")) {
              const path = node.querySelector("[data-title]")?.textContent?.trim();
              const item = items.find((candidate) => resolveFileDiffPath(candidate.fileDiff) === path);
              if (item) setFoldChoices((choices) => flipFileDiffFold(choices, item.id, foldOverride, false));
              return;
            }
          }
        }}><StyledDiffCodeView className="@container h-full overflow-auto [scrollbar-gutter:stable]" viewerRef={reveal.attach} items={items} options={options} /></div>
        {fileTreeOpen ? <aside className="flex w-[min(20rem,40%)] min-w-48 shrink-0 border-l border-border/60"><DiffFileTree ariaLabel={`Pull request #${input.pullRequest.number} files`} entries={entries} onSelectFile={(path) => { const item = items.find((candidate) => resolveFileDiffPath(candidate.fileDiff) === path); if (item) { setFoldChoices((choices) => withFileDiffFold(choices, item.id, false)); reveal.request(item.id); } }} /></aside> : null}
      </div>
      {nextCursor ? <div className="shrink-0 border-t border-border/60 p-2"><Button type="button" size="xs" variant="outline" className="w-full" disabled={loading} onClick={error ? onRetry : onLoadMore}>{error ? "Retry" : loading ? "Loading more files..." : "Load more files"}</Button></div> : null}
      {parsedSlices.map((parsed, index) => parsed?.kind === "raw" ? <pre key={index} className="max-h-48 overflow-auto whitespace-pre-wrap p-3 text-xs">{parsed.reason}{"\n"}{parsed.text}</pre> : null)}
    </div>
  );
}
