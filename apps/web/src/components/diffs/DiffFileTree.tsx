import { ChevronsDownUpIcon, ChevronsUpDownIcon } from "~/components/solar";
import type { GitStatusEntry } from "@pierre/trees";
import { FileTree, useFileTree } from "@pierre/trees/react";
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";

import { useStableCallback } from "~/hooks/useStableCallback";
import { useTheme } from "~/hooks/useTheme";
import { cn } from "~/lib/utils";
import {
  PIERRE_TREE_UNSAFE_CSS,
  pierreTreeStyle,
  titleClippedPierreTreeRow,
} from "~/pierre-tree-theme";

import {
  areAllDirectoriesExpanded,
  setAllDirectoriesExpanded,
  subscribeOncePerTask,
} from "../files/fileTreeExpansion";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import {
  buildDiffFileTreeUpdates,
  compareDiffFileTreeEntries,
  collectDirectoryPaths,
  diffFileTreeModel,
  type DiffFileTreeEntry,
} from "./diffFileTree.logic";
import { diffFileTreePositions } from "@goat2/client/diff-file-order";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

export type { DiffFileTreeEntry } from "./diffFileTree.logic";

interface DiffFileTreeProps {
  readonly entries: ReadonlyArray<DiffFileTreeEntry>;
  readonly onSelectFile: (path: string) => void;
  readonly selectedPath?: string | null;
  readonly revealRequestId?: number;
  readonly ariaLabel: string;
  readonly headerAccessory?: ReactNode;
  readonly footer?: ReactNode;
  /** Lazily opens once, then retains the tree's state while hidden in this panel session. */
  readonly open?: boolean;
  readonly className?: string;
}

export function DiffFileTree({ open = true, className, ...props }: DiffFileTreeProps) {
  const [hasOpened, setHasOpened] = useState(open);
  if (open && !hasOpened) setHasOpened(true);

  return (
    <aside hidden={!open} inert={!open} className={cn(open ? "flex" : "hidden", className)}>
      {hasOpened ? <DiffFileTreeContent {...props} /> : null}
    </aside>
  );
}

/**
 * A directory tree of the files in a diff. Every directory starts open: a diff is a short list
 * compared to a workspace, and the reader came for the files, not the folders.
 */
function DiffFileTreeContent({
  entries,
  onSelectFile,
  selectedPath = null,
  revealRequestId = 0,
  ariaLabel,
  headerAccessory,
  footer,
}: DiffFileTreeProps) {
  const t = useWebT();
  const { resolvedTheme } = useTheme();
  const [query, setQuery] = useState("");
  const normalizedQuery = query.trim().replaceAll("\\", "/").toLowerCase();
  const paths = entries.map((entry) => entry.path);
  const matchingFileCount = paths.filter((path) =>
    path.toLowerCase().includes(normalizedQuery),
  ).length;
  const presented = diffFileTreeModel(paths);
  const modelPaths = presented.paths;
  const icons = presented.icons;
  const directoryPaths = collectDirectoryPaths(modelPaths);
  const positions = diffFileTreePositions(modelPaths);
  const [ordering] = useState(() => {
    let currentPositions: ReadonlyMap<string, number> = new Map();
    return {
      sort: compareDiffFileTreeEntries(() => currentPositions),
      update: (nextPositions: ReadonlyMap<string, number>) => {
        currentPositions = nextPositions;
      },
    };
  });
  const gitStatus: ReadonlyArray<GitStatusEntry> = entries.flatMap((entry) =>
    entry.status === undefined
      ? []
      : [{ path: presented.modelPath(entry.path), status: entry.status }],
  );
  const syncingSelectionRef = useRef(false);
  const handledRevealRef = useRef<{ path: string; revealRequestId: number } | null>(null);
  const mountedPresentationRef = useRef<ReturnType<typeof diffFileTreeModel> | null>(null);
  const filterCollapsedDirectoriesRef = useRef<ReadonlyArray<string> | null>(null);

  // The tree model keeps the first selection handler it was given.
  const handleSelectionChange = useStableCallback((selectedPaths: ReadonlyArray<string>) => {
    if (syncingSelectionRef.current) return;
    const modelPath = selectedPaths.at(-1);
    if (modelPath && modelPaths.includes(modelPath)) {
      onSelectFile(presented.selectionPath(modelPath));
    }
  });

  const { model } = useFileTree({
    density: "compact",
    flattenEmptyDirectories: true,
    initialExpansion: "open",
    icons,
    onSelectionChange: handleSelectionChange,
    paths: [],
    search: false,
    sort: ordering.sort,
    unsafeCSS: PIERRE_TREE_UNSAFE_CSS,
  });
  const allDirectoriesExpanded = useSyncExternalStore(
    (listener) => subscribeOncePerTask(model, listener),
    () => areAllDirectoriesExpanded(model, directoryPaths),
  );

  useEffect(() => {
    model.setIcons(icons);
  }, [icons, model]);

  useEffect(() => {
    ordering.update(positions);
    const mounted = mountedPresentationRef.current;
    if (mounted?.paths === modelPaths) return;
    mountedPresentationRef.current = presented;
    if (mounted === null) {
      model.resetPaths(modelPaths);
    } else if (mounted.paths.every((path, index) => modelPaths[index] === path)) {
      const updates = buildDiffFileTreeUpdates(mounted.paths, modelPaths);
      if (updates.length > 0) model.batch(updates);
    } else {
      // A reset can turn a file path into a directory. Carry selection and focus
      // through real paths so paging keeps the same file without revealing it again.
      const focusedPath = model.getFocusedPath();
      const nextFocusedPath =
        focusedPath === null ? null : presented.modelPath(mounted.selectionPath(focusedPath));
      const selectedPaths = model
        .getSelectedPaths()
        .map((path) => presented.modelPath(mounted.selectionPath(path)))
        .filter((path) => path.endsWith("/") || modelPaths.includes(path));
      const collapsedDirectories = directoryPaths.filter((path) => {
        const directory = model.getItem(path);
        return (
          filterCollapsedDirectoriesRef.current === null &&
          directory !== null &&
          "isExpanded" in directory &&
          !directory.isExpanded()
        );
      });
      syncingSelectionRef.current = true;
      model.resetPaths(modelPaths);
      for (const path of model.getSelectedPaths()) model.getItem(path)?.deselect();
      for (const path of selectedPaths) model.getItem(path)?.select();
      queueMicrotask(() => {
        syncingSelectionRef.current = false;
      });
      for (const path of collapsedDirectories) {
        const directory = model.getItem(path);
        if (directory !== null && "collapse" in directory) directory.collapse();
      }
      if (
        nextFocusedPath !== null &&
        (modelPaths.includes(nextFocusedPath) || directoryPaths.includes(nextFocusedPath))
      ) {
        model.focusPath(nextFocusedPath);
      }
    }
    model.setGitStatus(gitStatus);
  }, [directoryPaths, gitStatus, model, modelPaths, ordering, positions, presented]);

  useEffect(() => {
    if (normalizedQuery) {
      // Search temporarily opens matching ancestors. Keep the unfiltered choices separately:
      // Pierre's search close also opens selected ancestors and closes newly arrived folders.
      if (filterCollapsedDirectoriesRef.current === null) {
        filterCollapsedDirectoriesRef.current = directoryPaths.filter((path) => {
          const directory = model.getItem(path);
          return directory !== null && "isExpanded" in directory && !directory.isExpanded();
        });
      }
      // A reordered refresh rebuilds Pierre's paths; reapply search to that new projection.
      model.setSearch(null);
      model.setSearch(normalizedQuery);
    } else if (filterCollapsedDirectoriesRef.current !== null) {
      model.setSearch(null);
      setAllDirectoriesExpanded(model, directoryPaths, true);
      for (const path of filterCollapsedDirectoriesRef.current) {
        const directory = model.getItem(path);
        if (directory !== null && "collapse" in directory) directory.collapse();
      }
      filterCollapsedDirectoriesRef.current = null;
    }
  }, [directoryPaths, model, normalizedQuery]);

  useEffect(() => {
    if (selectedPath === null) {
      handledRevealRef.current = null;
      return;
    }
    const modelPath = presented.modelPath(selectedPath);
    const item = model.getItem(modelPath);
    if (item === null || item.isDirectory()) {
      handledRevealRef.current = null;
      return;
    }
    const handled = handledRevealRef.current;
    if (handled?.path === selectedPath && handled.revealRequestId === revealRequestId) {
      return;
    }
    handledRevealRef.current = { path: selectedPath, revealRequestId };
    syncingSelectionRef.current = true;
    for (const path of model.getSelectedPaths()) {
      if (path !== modelPath) model.getItem(path)?.deselect();
    }
    let slash = modelPath.indexOf("/");
    while (slash !== -1) {
      const directory = model.getItem(modelPath.slice(0, slash + 1));
      if (directory !== null && "expand" in directory) directory.expand();
      slash = modelPath.indexOf("/", slash + 1);
    }
    item.select();
    model.scrollToPath(modelPath, { offset: "nearest" });
    queueMicrotask(() => {
      syncingSelectionRef.current = false;
    });
  }, [model, presented, revealRequestId, selectedPath]);

  return (
    <div data-glass-layer className="flex min-h-0 flex-1 flex-col bg-background">
      <div
        className="flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border bg-code px-2 text-[length:max(12px,0.75rem)] text-muted-foreground in-data-[preview-panel-mode=inline]:mb-3 in-data-[preview-panel-mode=inline]:h-7 in-data-[preview-panel-mode=inline]:min-h-7 in-data-[preview-panel-mode=inline]:border-b-transparent in-data-[preview-panel-mode=inline]:bg-transparent"
        data-surface-subheader
      >
        <span className="px-1 font-semibold text-foreground">{t("shortcuts.help.group.files")}</span>
        <span className="ml-auto tabular-nums">
          {normalizedQuery ? `${matchingFileCount} / ${entries.length}` : entries.length}
        </span>
        {headerAccessory}
        {directoryPaths.length > 0 ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost"
                  disabled={normalizedQuery.length > 0}
                  aria-label={
                    allDirectoriesExpanded ? t("changedFiles.collapseAllFolders") : t("changedFiles.expandAllFolders")
                  }
                  onClick={() =>
                    setAllDirectoriesExpanded(model, directoryPaths, !allDirectoriesExpanded)
                  }
                />
              }
            >
              {allDirectoriesExpanded ? (
                <ChevronsDownUpIcon className="size-3.5" />
              ) : (
                <ChevronsUpDownIcon className="size-3.5" />
              )}
            </TooltipTrigger>
            <TooltipPopup>
              {allDirectoriesExpanded ? t("changedFiles.collapseAllFolders") : t("changedFiles.expandAllFolders")}
            </TooltipPopup>
          </Tooltip>
        ) : null}
      </div>
      <div className="shrink-0 p-2">
        <Input
          size="compact"
          type="search"
          aria-label={t("fileView.diff.filterLabel")}
          placeholder={t("fileView.diff.filterPlaceholder")}
          value={query}
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && query.length > 0) {
              event.preventDefault();
              event.stopPropagation();
              setQuery("");
            }
          }}
        />
      </div>
      {matchingFileCount === 0 ? (
        <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
          {entries.length === 0 ? t("fileView.diff.noFiles") : t("fileView.diff.noMatches")}
        </p>
      ) : null}
      <div className={cn("min-h-0 flex-1", matchingFileCount === 0 ? "hidden" : "flex")}>
        <FileTree
          model={model}
          aria-label={ariaLabel}
          onClickCapture={(event) => {
            if (
              event.defaultPrevented ||
              event.button !== 0 ||
              event.ctrlKey ||
              event.metaKey ||
              event.shiftKey ||
              event.altKey
            ) {
              return;
            }
            // Pierre does not emit a selection change for its sole selected row.
            // Read selection before the row handles the click so new selections reveal only once.
            const selected = model.getSelectedPaths();
            const path = selected.length === 1 ? selected[0] : undefined;
            if (!path || !modelPaths.includes(path)) return;
            const clickedSelectedRow = event.nativeEvent
              .composedPath()
              .some(
                (node) =>
                  node instanceof HTMLElement && node.getAttribute("data-item-path") === path,
              );
            if (clickedSelectedRow) onSelectFile(presented.selectionPath(path));
          }}
          className="min-h-0 flex-1 overflow-hidden"
          style={pierreTreeStyle(resolvedTheme)}
          onPointerOver={titleClippedPierreTreeRow}
        />
      </div>
      {footer}
    </div>
  );
}
