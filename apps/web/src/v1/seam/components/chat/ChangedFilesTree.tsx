// Seam (lane F, wp7 / Wave 2C): replaces v1 apps/web/src/components/chat/ChangedFilesTree.tsx @916b5cc.
// Renders the turn's changed files card under assistant replies with per-file diff stats and click-to-open
// right-panel Diff surface navigation via onOpenTurnDiff.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { OrchestrationV2CheckpointFileTotals, RunId } from "@goat/contracts";
import { memo, useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import {
  ChevronRightIcon,
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  FileDiffIcon,
  FolderClosedIcon,
  FolderOpenIcon,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { DiffStatLabel, hasNonZeroStat } from "../../../components/chat/DiffStatLabel";
import type { TurnDiffFileChange } from "../../../types.ts";

export type ChangedFileContextMenuHandler = (filePath: string, event: MouseEvent) => void;

interface FolderGroup {
  readonly dir: string;
  readonly files: ReadonlyArray<TurnDiffFileChange>;
}

function groupFilesByDirectory(files: ReadonlyArray<TurnDiffFileChange>): ReadonlyArray<FolderGroup> {
  const byDir = new Map<string, TurnDiffFileChange[]>();
  for (const file of files) {
    const normalized = file.path.replaceAll("\\", "/");
    const lastSlash = normalized.lastIndexOf("/");
    const dir = lastSlash >= 0 ? normalized.slice(0, lastSlash) : "";
    let list = byDir.get(dir);
    if (!list) {
      list = [];
      byDir.set(dir, list);
    }
    list.push(file);
  }
  return [...byDir.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([dir, groupFiles]) => ({
      dir,
      files: groupFiles.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)),
    }));
}

export const ChangedFilesCard = memo(function ChangedFilesCard(props: {
  readonly runId: RunId;
  readonly files: ReadonlyArray<TurnDiffFileChange>;
  readonly totals: OrchestrationV2CheckpointFileTotals;
  readonly allDirectoriesExpanded: boolean;
  readonly resolvedTheme: "light" | "dark";
  readonly onToggleAllDirectories: () => void;
  readonly onOpenTurnDiff: (runId: RunId, filePath?: string) => void;
  readonly onFileContextMenu?: ChangedFileContextMenuHandler | undefined;
}) {
  const {
    runId,
    files,
    totals,
    allDirectoriesExpanded,
    onToggleAllDirectories,
    onOpenTurnDiff,
    onFileContextMenu,
  } = props;
  const [dirOverrides, setDirOverrides] = useState<Record<string, boolean>>({});
  const groups = useMemo(() => groupFilesByDirectory(files), [files]);
  const [allOpenOverride, setAllOpenOverride] = useState<boolean | null>(() =>
    allDirectoriesExpanded ? null : groups.length <= 3 ? true : null,
  );
  const prevAllExpandedRef = useRef(allDirectoriesExpanded);
  const clickingToggleRef = useRef(false);
  useEffect(() => {
    if (prevAllExpandedRef.current === allDirectoriesExpanded) return;
    prevAllExpandedRef.current = allDirectoriesExpanded;
    if (clickingToggleRef.current) {
      clickingToggleRef.current = false;
      return;
    }
    setAllOpenOverride(null);
  }, [allDirectoriesExpanded]);
  const effectiveAllExpanded = allOpenOverride ?? allDirectoriesExpanded;
  const hasDirectories = groups.some((g) => g.dir.length > 0);
  const hiddenFileCount = Math.max(0, totals.count - files.length);

  if (files.length === 0) return null;

  const isDirOpen = (dir: string) => {
    if (dir === "") return true;
    const override = dirOverrides[dir];
    return override !== undefined ? override : effectiveAllExpanded;
  };

  return (
    <div
      className="@container/changed-files mt-3 rounded-lg border border-border/60 bg-secondary/70"
      data-changed-files-card={runId}
      data-changed-files-state="tree"
    >
      <div
        data-changed-files-header=""
        className="flex items-center justify-between gap-2 rounded-t-lg px-3 py-2"
      >
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-xs font-medium text-foreground">
          <span>
            {totals.count.toLocaleString()} changed file{totals.count === 1 ? "" : "s"}
          </span>
          {hasNonZeroStat(totals) ? (
            <DiffStatLabel
              additions={totals.additions}
              deletions={totals.deletions}
              layout="inline"
              className="text-xs leading-4"
            />
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {hasDirectories ? (
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    type="button"
                    size="icon-xs"
                    variant="ghost-muted"
                    aria-label={effectiveAllExpanded ? "Collapse all folders" : "Expand all folders"}
                    data-scroll-anchor-ignore
                    onClick={() => {
                      const next = !effectiveAllExpanded;
                      setDirOverrides({});
                      setAllOpenOverride(next);
                      clickingToggleRef.current = true;
                      onToggleAllDirectories();
                    }}
                  />
                }
              >
                {effectiveAllExpanded ? (
                  <ChevronsDownUpIcon className="size-3" />
                ) : (
                  <ChevronsUpDownIcon className="size-3" />
                )}
              </TooltipTrigger>
              <TooltipPopup side="top">
                {effectiveAllExpanded ? "Collapse all folders" : "Expand all folders"}
              </TooltipPopup>
            </Tooltip>
          ) : null}
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  size="xs"
                  variant="ghost-muted"
                  aria-label="Open diff"
                  data-open-turn-diff={runId}
                  onClick={() => onOpenTurnDiff(runId, files[0]?.path)}
                />
              }
            >
              <FileDiffIcon className="size-3" />
              <span className="hidden @[20rem]/changed-files:inline">Open diff</span>
            </TooltipTrigger>
            <TooltipPopup side="top">Open the full diff</TooltipPopup>
          </Tooltip>
        </div>
      </div>
      <div className="flex flex-col gap-0.5 px-1.5 pb-1.5">
        {groups.map((group) => {
          const open = isDirOpen(group.dir);
          return (
            <div key={group.dir || "."} className="flex flex-col">
              {group.dir ? (
                <button
                  type="button"
                  className="flex min-w-0 items-center gap-1.5 rounded-md px-1.5 py-1 text-left text-xs text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                  aria-expanded={open}
                  onClick={() =>
                    setDirOverrides((prev) => ({
                      ...prev,
                      [group.dir]: !open,
                    }))
                  }
                >
                  <ChevronRightIcon
                    className={`size-3 shrink-0 transition-transform ${open ? "rotate-90" : ""}`}
                    aria-hidden="true"
                  />
                  {open ? (
                    <FolderOpenIcon className="size-3.5 shrink-0" aria-hidden="true" />
                  ) : (
                    <FolderClosedIcon className="size-3.5 shrink-0" aria-hidden="true" />
                  )}
                  <span className="min-w-0 truncate font-mono">{group.dir}</span>
                </button>
              ) : null}
              {open
                ? group.files.map((file) => {
                    const normalized = file.path.replaceAll("\\", "/");
                    const basename = normalized.split("/").at(-1) ?? normalized;
                    return (
                      <button
                        key={file.path}
                        type="button"
                        data-changed-file-row={file.path}
                        className={`flex min-w-0 items-center justify-between gap-2 rounded-md py-1 pr-2 text-left text-xs text-foreground/90 hover:bg-accent/60 ${
                          group.dir ? "pl-7" : "pl-2"
                        }`}
                        title={file.path}
                        onClick={() => onOpenTurnDiff(runId, file.path)}
                        onContextMenu={(event) => onFileContextMenu?.(file.path, event)}
                      >
                        <span className="min-w-0 truncate font-mono">{basename}</span>
                        {hasNonZeroStat(file) ? (
                          <DiffStatLabel
                            additions={file.additions}
                            deletions={file.deletions}
                            layout="inline"
                            className="shrink-0 text-xs leading-4"
                          />
                        ) : null}
                      </button>
                    );
                  })
                : null}
            </div>
          );
        })}
      </div>
      {hiddenFileCount > 0 ? (
        <div className="px-3 pb-2">
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            onClick={() => onOpenTurnDiff(runId, files[0]?.path)}
          >
            {hiddenFileCount.toLocaleString()} more file{hiddenFileCount === 1 ? "" : "s"} in the full diff
          </Button>
        </div>
      ) : null}
    </div>
  );
});
