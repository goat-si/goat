import { useTimelineThreadId } from "~/state/queries";
// GOAT 2 adaptation (P3-F git colours, scripts/v1-lift.d/files.txt): besides v1's ignored dimming, the tree gets
// the workspace's changed paths from the seam hook (useDirectoryEntries gitStatus) for Pierre's git colours. GOAT 2
// adaptation (lane FC): an optional headerTrailing slot renders after the keyboard help, so the Files surface can put
// its tree toggle at the right end of this header. GOAT 2 adaptation (New folder): an optional onCreateFolder adds a New
// folder button to this header and to the row menu; both open one inline name field under the header, and the made
// folder is revealed and selected once its parent lists it. Otherwise verbatim.
import { useGT } from "gt-react";
import { ChevronsDownUpIcon, ChevronsUpDownIcon, FolderPlusIcon } from "~/components/solar";
import { RefreshIcon } from "~/components/ui/refresh-icon";
import type {
  ContextMenuItem as TreeContextMenuItem,
  ContextMenuOpenContext as TreeContextMenuOpenContext,
} from "@pierre/trees";
import type { EnvironmentId, ProjectEntry } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { FileTree, useFileTree, useFileTreeSearch, useFileTreeSelector } from "@pierre/trees/react";
import { settlePromise } from "~/lib/atomCommands.ts";
import { serializeComposerFileLink } from "@goat2/client/composer-trigger";
import { resolveWorkspaceFilePath } from "@goat2/client/path";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import * as Cause from "effect/Cause";
import { useEffect, useRef, useState, type ReactNode, type RefObject } from "react";

import { Button } from "~/components/ui/button";
import { InputGroup, InputGroupInput } from "~/components/ui/input-group";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { useComposerHandleContext } from "~/composerHandleContext";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import { useStableCallback } from "~/hooks/useStableCallback";
import { useTheme } from "~/hooks/useTheme";
import { useWorkspaceMutationRefresh } from "~/hooks/useWorkspaceMutationRefresh";
import { useFileContextMenu, type FileContextMenuAction } from "~/fileContextMenu";
import { readLocalApi } from "~/localApi";
import { GOAT_PIERRE_ICONS } from "~/pierre-icons";
import {
  PIERRE_TREE_UNSAFE_CSS,
  pierreTreeStyle,
  titleClippedPierreTreeRow,
} from "~/pierre-tree-theme";
import { primaryServerKeybindingsAtom } from "~/state/server";

import { joinHostPath } from "./filePath";
import {
  copyFilePathsForCommand,
  hasRelativeCopyPaths,
  type FilePathCopyCommand,
} from "./filePathCopyShortcut";
import { FileShortcutsHelp } from "./FileShortcutsHelp";
import { fileViewShortcutLabel } from "./fileViewCommands";
import { useFileTreeActions } from "./useFileTreeActions";
import { useFileTreeKeyboard } from "./useFileTreeKeyboard";
import { createFileTreeDragMentionController } from "./fileTreeDragMention";
import {
  areAllDirectoriesExpanded,
  coalesceReentrantCalls,
  onlyChildren,
  readExpandedDirectories,
  setAllDirectoriesExpanded,
  writeExpandedDirectories,
} from "./fileTreeExpansion";
import { buildFileTreePathUpdates, shouldRebuildFileTree } from "./fileTreePathReconciliation";
import { loadFileAncestors } from "./loadFileAncestors";
import { useDirectoryEntries } from "./useDirectoryEntries";
import { NewFolderField } from "./NewFolderField";
import { FILE_TREE_FOCUS_REQUEST } from "./fileTreeShortcuts";
import { useWebT, webT } from "../../i18n/index";
import { useProjectPathSearch } from "~/state/queries";
import "../../i18n/groups/fileView.ts";

interface FileBrowserPanelProps {
  environmentId: EnvironmentId;
  cwd: string;
  workspaceRoot?: string;
  projectName: string;
  selectedPath: string | null;
  selectedPathRevealId: number;
  onOpenFile: (relativePath: string) => void;
  /** Host-folder entries use absolute paths. Avoid full traversal: disable expand-all and search only
   * loaded folders. */
  hostFolder?: boolean;
  /** Explicit directoryPath base under `workspaceRoot` for switched Files roots (both local and remote). */
  baseDirectory?: string;
  /** Disable whole-workspace path search when browsing a non-default subfolder root. */
  disablePathSearch?: boolean;
  onRefreshSelectedFile?: () => void;
  workspaceMutationId: string | null;
  /** GOAT 2: a control rendered last in the header, after the keyboard help (the Files surface's tree toggle). */
  headerTrailing?: ReactNode;
  /** GOAT 2 New folder: makes the folder (tree-relative, `a/b` nests) and answers its path or what to show. */
  onCreateFolder?: (
    relativePath: string,
  ) => Promise<{ readonly relativePath: string } | { readonly error: string }>;
}

function treePath(entry: ProjectEntry): string {
  return entry.kind === "directory" ? `${entry.path}/` : entry.path;
}

function RefreshFilesButton(props: {
  isPending: boolean;
  onRefresh: () => void;
  shortcut: string | null;
}) {
  const gt = useGT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={gt("Refresh workspace files")}
            onClick={props.onRefresh}
          />
        }
      >
        <RefreshIcon refreshing={props.isPending} />
      </TooltipTrigger>
      <TooltipPopup>
        {props.isPending ? gt("Refreshing…") : gt("Refresh files")}
        {props.shortcut ? (
          <span className="ms-2 text-muted-foreground">{props.shortcut}</span>
        ) : null}
      </TooltipPopup>
    </Tooltip>
  );
}

function FileSearchField({
  ref,
  ...props
}: {
  ariaLabel: string;
  name: string;
  ref: RefObject<HTMLInputElement | null>;
  onClose: () => void;
  onFocusTree: () => void;
  onValueChange: (value: string) => void;
  value: string;
}) {
  const gt = useGT();
  return (
    <InputGroup variant="ghost" className="h-7 min-w-0 flex-1">
      {/* Native search inputs clear on Escape even during IME composition. */}
      <InputGroupInput
        ref={ref}
        type="text"
        role="searchbox"
        name={props.name}
        size="sm"
        value={props.value}
        aria-label={props.ariaLabel}
        placeholder={gt("Search files")}
        data-workspace-focus-default
        spellCheck={false}
        onChange={(event) => props.onValueChange(event.target.value)}
        onKeyDown={(event) => {
          // VS Code and JetBrains step from the filter into its results with ArrowDown.
          const plain = !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
          if (event.key === "ArrowDown" && plain && !event.nativeEvent.isComposing) {
            event.preventDefault();
            props.onFocusTree();
            return;
          }
          if (event.key !== "Escape" || event.nativeEvent.isComposing || event.keyCode === 229)
            return;
          if (props.value || event.repeat) {
            event.preventDefault();
            event.stopPropagation();
            if (props.value) props.onClose();
            return;
          }
          props.onClose();
          event.currentTarget.blur();
        }}
      />
    </InputGroup>
  );
}

function buildTreeEntries(
  directoryEntries: readonly ProjectEntry[],
  searchEntries: readonly ProjectEntry[],
  searchPending: boolean,
  query: string,
) {
  const result = new Map(directoryEntries.map((entry) => [entry.path, entry]));
  if (query.trim() && !searchPending) {
    for (const entry of searchEntries) {
      if (!result.has(entry.path)) result.set(entry.path, entry);
      const segments = entry.path.split("/");
      for (let index = 1; index < segments.length; index++) {
        const path = segments.slice(0, index).join("/");
        if (!result.has(path)) result.set(path, { path, kind: "directory" });
      }
    }
  }
  const entries = [...result.values()];
  const entryKinds: ReadonlyMap<string, ProjectEntry["kind"]> = new Map(
    entries.map((entry) => [entry.path, entry.kind] as const),
  );
  const treePaths = entries.map(treePath);
  const directories = entries.filter((entry) => entry.kind === "directory");
  const directoryPaths = directories.map(treePath);
  // Expanding a folder lists it, and an ignored one such as `node_modules` can hold tens of
  // thousands, so expand all skips ignored folders. They still open by hand.
  const expandableDirectoryPaths = directories.filter((entry) => !entry.ignored).map(treePath);
  return { entries, entryKinds, treePaths, directoryPaths, expandableDirectoryPaths };
}

// A symlink to its own parent lists itself as an only child without end.
const MAX_FOLDERS_OPENED_WITH_PARENT = 16;

export default function FileBrowserPanel({
  environmentId,
  cwd,
  workspaceRoot = cwd,
  projectName,
  selectedPath,
  selectedPathRevealId,
  onOpenFile,
  onRefreshSelectedFile,
  workspaceMutationId,
  hostFolder = false,
  baseDirectory,
  disablePathSearch = false,
  headerTrailing,
  onCreateFolder,
}: FileBrowserPanelProps) {
  const gt = useGT();
  const t = useWebT();
  const canCreateFolder = onCreateFolder !== undefined && !hostFolder;
  // The folder a New folder goes in ("" is the workspace root), or null while no name field is open.
  const [newFolderParent, setNewFolderParent] = useState<string | null>(null);
  // A made folder to select once the tree lists it.
  const pendingCreatedRef = useRef<string | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const threadId = useTimelineThreadId();
  const panelPath = (relativePath: string) =>
    hostFolder
      ? joinHostPath(cwd, relativePath)
      : cwd !== workspaceRoot
        ? resolveWorkspaceFilePath(relativePath, cwd)
        : relativePath;
  const { resolvedTheme } = useTheme();
  const composerRef = useComposerHandleContext();
  const fileContextMenu = useFileContextMenu(environmentId);
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  // Copies resolve against the thread's workspace root, so a host folder's
  // rows copy host paths and offer a relative path only inside the workspace.
  const copyTreePaths = (command: FilePathCopyCommand, rows: readonly string[]) =>
    copyFilePathsForCommand(command, rows.map(panelPath), workspaceRoot);
  const treeActions = useFileTreeActions({
    environmentId,
    cwd,
    workspaceRoot,
    panelPath,
    entryKind: (row) => entryKindsRef.current.get(row),
    fileContextMenu,
  });
  const {
    entries: directoryEntries,
    gitStatus,
    gitStatusPartial,
    load,
    refresh,
    revalidate,
    ready,
    error,
    isPending,
    loadingDirectories,
  } = useDirectoryEntries(environmentId, cwd, {
    hostFolder,
    workspaceRoot,
    ...(baseDirectory !== undefined ? { baseDirectory } : {}),
  });
  const [query, setQuery] = useState("");
  const [expandAll, setExpandAll] = useState(false);
  const pathSearch = useProjectPathSearch(
    {
      environmentId,
      cwd: hostFolder || disablePathSearch ? null : cwd,
      query: query.slice(0, 256),
      threadId,
    },
    200,
  );
  const { entries, entryKinds, treePaths, directoryPaths, expandableDirectoryPaths } =
    buildTreeEntries(directoryEntries, pathSearch.entries, pathSearch.isPending, query);
  const entryKindsRef = useRef(entryKinds);
  const previousTreePathsRef = useRef<readonly string[] | null>(null);
  const syncingSelectionRef = useRef(false);
  const treeSelectionPathRef = useRef<string | null>(null);
  const selectedTreePathsRef = useRef<readonly string[]>([]);
  const handledRevealRef = useRef<{ path: string; revealId: number } | null>(null);
  // Tree path of the revealed row. Folders restored or loaded later insert rows above it, so each
  // path update scrolls to it again until the user takes over the scroll position.
  const followedRevealRef = useRef<string | null>(null);

  // Shadow-DOM row rects are unreliable; capture the composed contextmenu event's viewport position.
  const contextMenuPointerRef = useRef<{ x: number; y: number; at: number } | null>(null);
  useEffect(() => {
    const capturePointer = (event: MouseEvent) => {
      contextMenuPointerRef.current = { x: event.clientX, y: event.clientY, at: event.timeStamp };
    };
    document.addEventListener("contextmenu", capturePointer, true);
    return () => document.removeEventListener("contextmenu", capturePointer, true);
  }, []);

  const showEntryContextMenu = useStableCallback(
    (item: TreeContextMenuItem, context: TreeContextMenuOpenContext) => {
      const api = readLocalApi();
      if (!api) {
        context.close();
        return;
      }
      const relativePath = item.path.replace(/\/$/, "");
      const mention = serializeComposerFileLink(panelPath(relativePath));
      const pointer = contextMenuPointerRef.current;
      const pointerIsFresh = pointer !== null && performance.now() - pointer.at < 1000;
      const anchorRect = context.anchorElement.getBoundingClientRect();
      const position = pointerIsFresh
        ? { x: pointer.x, y: pointer.y }
        : { x: anchorRect.left, y: anchorRect.bottom };
      const fileTarget = { environmentId, filePath: relativePath, workspaceRoot: cwd };
      const fileMenuItems = fileContextMenu
        .buildItems(fileTarget)
        .filter((entry) => entry.id !== "copy-relative" && entry.id !== "copy-full");
      // Right-clicking inside a multi-selection copies all of it, as in VS Code.
      const selectedPaths = selectedTreePathsRef.current;
      const copyRows =
        selectedPaths.length > 1 && selectedPaths.includes(item.path)
          ? selectedPaths.map((path) => path.replace(/\/$/, ""))
          : [relativePath];
      const newFolderIn =
        item.kind === "directory"
          ? relativePath
          : relativePath.slice(0, Math.max(0, relativePath.lastIndexOf("/")));
      // The tree's outside-click handler would dismiss the app menu before click.
      context.close({ restoreFocus: !pointerIsFresh });
      // Native menus have no tooltips, so the label names the root relative paths start at.
      const workspaceName = workspaceRoot.split(/[\\/]/).findLast(Boolean) ?? workspaceRoot;
      const hasRelativePath = hasRelativeCopyPaths(copyRows.map(panelPath), workspaceRoot);
      void settlePromise(async () => {
        const clicked = await api.contextMenu.show(
          [
            ...(canCreateFolder ? [{ id: "new-folder", label: t("files.newFolder.menu") }] : []),
            ...fileMenuItems,
            ...(hasRelativePath
              ? [
                  {
                    id: "copy-relative",
                    label: webT(
                      copyRows.length > 1 ? "fileView.copy.relativePathFromOther" : "fileView.copy.relativePathFromOne",
                      { folder: workspaceName },
                    ),
                  },
                ]
              : []),
            { id: "copy-full", label: webT(copyRows.length > 1 ? "fileView.copy.fullPaths" : "chat.copyFullPath") },
            { id: "copy-name", label: copyRows.length > 1 ? webT("fileView.copy.nameOther") : webT("fileView.copy.nameOne") },
            ...(copyRows.length === 1 && item.kind === "file"
              ? [{ id: "copy-contents", label: webT("files.preview.copyContents") }]
              : []),
            { id: "copy-mention", label: webT("fileView.copy.mention") },
            { id: "add-to-chat", label: webT("fileView.chat.add") },
          ],
          position,
        );
        if (clicked === null) return;
        if (clicked === "new-folder") {
          setNewFolderParent(newFolderIn);
          return;
        }
        if (clicked === "copy-name") {
          await treeActions.copyNames(copyRows);
          return;
        }
        if (clicked === "copy-contents") {
          await treeActions.copyContents(copyRows);
          return;
        }
        if (clicked === "copy-relative" || clicked === "copy-full") {
          await copyTreePaths(
            clicked === "copy-full" ? "files.copyPath" : "files.copyRelativePath",
            copyRows,
          );
          return;
        }
        // Open-with submenu ids are absent from the top-level item list.
        const isFileMenuAction =
          fileMenuItems.some((entry) => entry.id === clicked) || clicked.startsWith("editor:");
        if (isFileMenuAction) {
          await fileContextMenu.activate(clicked as FileContextMenuAction, fileTarget);
          return;
        }
        if (clicked === "copy-mention") {
          try {
            await writeTextToClipboard(mention);
            toastManager.add({
              type: "success",
              title: webT("fileView.copy.mentionCopied"),
              description: relativePath,
            });
          } catch (error) {
            toastManager.add({
              type: "error",
              title: webT("fileView.copy.mentionFailed"),
              description: error instanceof Error ? error.message : webT("forge.publish.errorFallback"),
            });
          }
          return;
        }
        if (clicked === "add-to-chat") {
          const composer = composerRef?.current;
          if (!composer) {
            toastManager.add({
              type: "error",
              title: webT("fileView.chat.addFailed"),
              description: webT("fileView.chat.openFirst"),
            });
            return;
          }
          const inserted = composer.insertTextAtEnd(`${mention} `, { ensureLeadingBoundary: true });
          if (!inserted) {
            toastManager.add({
              type: "error",
              title: webT("fileView.chat.addFailed"),
              description: webT("fileView.chat.notReady"),
            });
          }
        }
      }).then((result) => {
        if (!AsyncResult.isSuccess(result)) throw Cause.squash(result.cause);
      });
    },
  );

  const loadingDirectoriesRef = useRef(loadingDirectories);
  const revalidateDirectory = useStableCallback(revalidate);
  const dragMention = createFileTreeDragMentionController({ mentionPath: panelPath });
  const { model } = useFileTree({
    composition: {
      contextMenu: {
        triggerMode: "right-click",
        onOpen: (item, context) => {
          showEntryContextMenu(item, context);
        },
      },
    },
    dragAndDrop: { canDrop: () => false },
    density: "compact",
    fileTreeSearchMode: "hide-non-matches",
    flattenEmptyDirectories: true,
    initialExpansion: "closed",
    icons: GOAT_PIERRE_ICONS,
    onSelectionChange: (selectedPaths) => {
      selectedTreePathsRef.current = selectedPaths;
      // Update drag selection even for reveals so subsequent drags cannot use stale paths.
      dragMention.handleSelectionChange(selectedPaths);
      if (syncingSelectionRef.current) return;
      if (dragMention.isDragInProgress()) {
        return;
      }
      const selectedPath = selectedPaths.at(-1)?.replace(/\/$/, "");
      if (selectedPath && entryKindsRef.current.get(selectedPath) === "file") {
        treeSelectionPathRef.current = selectedPath;
        onOpenFile(panelPath(selectedPath));
      }
    },
    paths: [],
    renderRowDecoration: ({ item, row }) => {
      const path = item.path.replace(/\/$/, "");
      const open = row.kind === "directory" && row.isExpanded;
      // Pierre calls this for the rows it renders, which is the only sign of what is on screen.
      revalidateDirectory(open ? path : path.slice(0, Math.max(0, path.lastIndexOf("/"))));
      return open && loadingDirectoriesRef.current.has(path)
        ? { icon: "goat-tree-icon-loading", title: webT("app.loading") }
        : null;
    },
    search: false,
    onSearchChange: (value) => setQuery(value ?? ""),
    unsafeCSS: PIERRE_TREE_UNSAFE_CSS,
  });
  useEffect(() => {
    if (loadingDirectoriesRef.current === loadingDirectories) return;
    loadingDirectoriesRef.current = loadingDirectories;
    model.setComposition(model.getComposition());
  }, [loadingDirectories, model]);
  const search = useFileTreeSearch(model);
  // Pierre restores the unfiltered tree when a search has no matches.
  const hasNoSearchMatches = search.value.trim().length > 0 && search.matchingPaths.length === 0;
  const allDirectoriesExpanded = useFileTreeSelector(model, (currentModel) =>
    areAllDirectoriesExpanded(currentModel, expandableDirectoryPaths),
  );
  const setAllExpanded = (expanded: boolean) => {
    setExpandAll(expanded);
    setAllDirectoriesExpanded(
      model,
      expanded ? expandableDirectoryPaths : directoryPaths,
      expanded,
    );
  };
  const toggleAllDirectories = () => setAllExpanded(!(expandAll || allDirectoriesExpanded));
  const closeSearch = () => {
    setQuery("");
    search.close();
  };
  const expandedPathsRef = useRef(new Set<string>());
  const expansionRoot = `${environmentId}:${cwd}`;
  // Folders expanded when the panel last unmounted; each reopens once lazy loading lists it.
  const [pendingExpandedPaths] = useState(() => new Set(readExpandedDirectories(expansionRoot)));
  // Folders just opened and not listed yet, with how many only-child folders may open below each.
  // Pierre merges such a chain into one row that takes its open state from the last folder.
  const openingPathsRef = useRef(new Map<string, number>());
  useEffect(() => {
    const currentPaths = new Set(directoryPaths);
    for (const path of expandedPathsRef.current) {
      if (!currentPaths.has(path)) expandedPathsRef.current.delete(path);
    }
    for (const path of openingPathsRef.current.keys()) {
      if (!currentPaths.has(path)) openingPathsRef.current.delete(path);
    }
    let childrenByParent: ReadonlyMap<string, ProjectEntry | null> | null = null;
    const openOnlyChild = (path: string) => {
      const remaining = openingPathsRef.current.get(path);
      if (remaining === undefined) return;
      if (childrenByParent === null) childrenByParent = onlyChildren(directoryEntries);
      const child = childrenByParent.get(path.replace(/\/$/, ""));
      if (child === undefined) return;
      // Like expand all, leave an ignored folder such as `node_modules` to open by hand.
      const opensChild =
        child?.kind === "directory" &&
        (!child.ignored ||
          directoryEntries.some((entry) => entry.ignored && treePath(entry) === path));
      if (!opensChild || remaining === 0) {
        openingPathsRef.current.delete(path);
        return;
      }
      const childItem = model.getItem(treePath(child));
      // The listing reaches the tree after this effect, which notifies again.
      if (!childItem || !("expand" in childItem)) return;
      openingPathsRef.current.delete(path);
      if (childItem.isExpanded()) return;
      openingPathsRef.current.set(treePath(child), remaining - 1);
      childItem.expand();
    };
    // Restoring calls item.expand(), which notifies subscribers synchronously.
    const loadExpanded = coalesceReentrantCalls(() => {
      if (model.isSearchOpen()) return;
      let changed = false;
      for (const path of directoryPaths) {
        const item = model.getItem(path);
        const restored = item?.isDirectory() && pendingExpandedPaths.delete(path);
        if (restored && item && "expand" in item) item.expand();
        if (item?.isDirectory() && "isExpanded" in item && item.isExpanded()) {
          if (!expandedPathsRef.current.has(path)) {
            expandedPathsRef.current.add(path);
            changed = true;
            if (!restored && !openingPathsRef.current.has(path)) {
              openingPathsRef.current.set(path, MAX_FOLDERS_OPENED_WITH_PARENT);
            }
            void load(path.replace(/\/$/, ""));
          }
          openOnlyChild(path);
        } else {
          if (item?.isDirectory() && expandedPathsRef.current.has(path)) setExpandAll(false);
          openingPathsRef.current.delete(path);
          if (expandedPathsRef.current.delete(path)) changed = true;
        }
      }
      if (changed) {
        writeExpandedDirectories(expansionRoot, [
          ...expandedPathsRef.current,
          ...pendingExpandedPaths,
        ]);
      }
    });
    loadExpanded();
    return model.subscribe(loadExpanded);
  }, [directoryEntries, directoryPaths, expansionRoot, load, model, pendingExpandedPaths]);
  useEffect(() => {
    model.setGitStatus([
      ...entries
        .filter((entry) => entry.ignored)
        .map((entry) => ({
          path: treePath(entry),
          status: "ignored" as const,
        })),
      ...gitStatus,
    ]);
  }, [entries, gitStatus, model]);
  useEffect(() => {
    if (!selectedPath) return;
    const controller = new AbortController();
    void loadFileAncestors(selectedPath, load, { signal: controller.signal });
    return () => {
      controller.abort();
    };
  }, [load, selectedPath]);
  const stopFollowingReveal = () => {
    followedRevealRef.current = null;
  };
  const handleSearchValueChange = (value: string) => {
    setQuery(value);
    if (value.trim().length === 0) {
      search.close();
      return;
    }
    search.setValue(value);
  };
  const refreshDirectories = () => {
    refresh();
    // Renders the rows again, so each one on screen revalidates the folders it comes from.
    model.setComposition(model.getComposition());
  };
  const handleRefresh = () => {
    refreshDirectories();
    if (query.trim()) pathSearch.refresh();
    onRefreshSelectedFile?.();
  };
  // GOAT 2 New folder: once the tree lists the made folder, its parents open and it is selected and shown.
  const revealCreatedFolder = useStableCallback(() => {
    const path = pendingCreatedRef.current;
    if (path === null) return;
    const treeKey = `${path}/`;
    const created = model.getItem(treeKey);
    if (!created) return;
    pendingCreatedRef.current = null;
    for (const selected of model.getSelectedPaths()) model.getItem(selected)?.deselect();
    let ancestor = "";
    for (const segment of path.split("/").slice(0, -1)) {
      ancestor = ancestor ? `${ancestor}/${segment}` : segment;
      const item = model.getItem(`${ancestor}/`);
      if (item && "expand" in item) item.expand();
    }
    created.select();
    model.scrollToPath(treeKey, { focus: true, offset: "center" });
    followedRevealRef.current = null;
    // The row draws on the next frame; keyboard focus moves to it then (arrows and Enter go on from the new folder).
    requestAnimationFrame(() => panelRef.current?.dispatchEvent(new CustomEvent(FILE_TREE_FOCUS_REQUEST)));
  });
  const createFolder = async (name: string): Promise<string | null> => {
    if (!onCreateFolder || newFolderParent === null) return null;
    const result = await onCreateFolder(newFolderParent ? `${newFolderParent}/${name}` : name);
    if ("error" in result) return result.error;
    setNewFolderParent(null);
    pendingCreatedRef.current = result.relativePath;
    refreshDirectories();
    void loadFileAncestors(result.relativePath, load, { signal: new AbortController().signal });
    revealCreatedFolder();
    return null;
  };
  // The header's New folder goes in the selected folder, or beside the selected file, else at the root.
  const newFolderFromSelection = () => {
    const selected = selectedTreePathsRef.current.at(-1)?.replace(/\/$/, "");
    if (!selected) return "";
    return entryKindsRef.current.get(selected) === "directory"
      ? selected
      : selected.slice(0, Math.max(0, selected.lastIndexOf("/")));
  };
  useWorkspaceMutationRefresh({
    mutationId: workspaceMutationId,
    refresh: () => {
      refreshDirectories();
      if (query.trim()) pathSearch.refresh();
    },
    resourceKey: `files:${environmentId}:${cwd}`,
  });

  useEffect(() => {
    if (!ready) return;
    if (previousTreePathsRef.current === treePaths) return;
    entryKindsRef.current = entryKinds;
    const previousTreePaths = previousTreePathsRef.current;
    previousTreePathsRef.current = treePaths;
    if (previousTreePaths === null) {
      model.resetPaths(treePaths);
      return;
    }
    const updates = buildFileTreePathUpdates(previousTreePaths, treePaths);
    if (shouldRebuildFileTree(previousTreePaths, treePaths, updates)) {
      // A reset keeps old search matches, so search closes first and recomputes afterwards.
      const activeSearch = model.isSearchOpen() ? model.getSearchValue() : null;
      if (activeSearch !== null) model.closeSearch();
      model.resetPaths(treePaths, { initialExpandedPaths: [...expandedPathsRef.current] });
      if (activeSearch !== null) model.setSearch(activeSearch);
    } else if (updates.length > 0) {
      model.batch(updates);
    } else {
      return;
    }
    if (followedRevealRef.current !== null) {
      model.scrollToPath(followedRevealRef.current, { focus: false, offset: "center" });
    }
    revealCreatedFolder();
  }, [ready, entryKinds, model, treePaths, revealCreatedFolder]);

  useEffect(() => {
    if (expandAll && !query.trim())
      setAllDirectoriesExpanded(model, expandableDirectoryPaths, true);
  }, [expandableDirectoryPaths, expandAll, model, query]);

  useEffect(() => {
    if (!selectedPath) {
      handledRevealRef.current = null;
      followedRevealRef.current = null;
      return;
    }
    const selectedKind = entryKinds.get(selectedPath);
    if (selectedKind === undefined) {
      handledRevealRef.current = null;
      return;
    }
    const revealRequest = { path: selectedPath, revealId: selectedPathRevealId };
    const handledReveal = handledRevealRef.current;
    // Refresh rebuilds treePaths; replaying handled reveals would close search and steal focus.
    if (
      handledReveal?.path === revealRequest.path &&
      handledReveal.revealId === revealRequest.revealId
    ) {
      return;
    }
    const selectedTreePath = selectedKind === "directory" ? `${selectedPath}/` : selectedPath;
    const selectedItem = model.getItem(selectedTreePath);
    if (!selectedItem) return;

    // Reveal only external selections; tree selections are visible and re-revealing would close search.
    const selectedInTree = model
      .getSelectedPaths()
      .some((path) => path.replace(/\/$/, "") === selectedPath);
    if (selectedInTree && treeSelectionPathRef.current === selectedPath) {
      treeSelectionPathRef.current = null;
      handledRevealRef.current = revealRequest;
      followedRevealRef.current = null;
      return;
    }
    treeSelectionPathRef.current = null;
    handledRevealRef.current = revealRequest;

    syncingSelectionRef.current = true;
    setQuery("");
    model.closeSearch();
    for (const path of model.getSelectedPaths()) {
      model.getItem(path)?.deselect();
    }

    // Directory paths include trailing slashes; ancestor lookups must match.
    const segments = selectedPath.split("/");
    let ancestorPath = "";
    for (const segment of segments.slice(0, -1)) {
      ancestorPath = ancestorPath ? `${ancestorPath}/${segment}` : segment;
      const item = model.getItem(`${ancestorPath}/`) ?? model.getItem(ancestorPath);
      if (item && "expand" in item) item.expand();
    }

    if ("expand" in selectedItem) selectedItem.expand();
    selectedItem.select();
    model.scrollToPath(selectedTreePath, {
      focus: true,
      offset: "center",
    });
    followedRevealRef.current = selectedTreePath;
    queueMicrotask(() => {
      syncingSelectionRef.current = false;
    });
  }, [entryKinds, model, selectedPath, selectedPathRevealId]);

  // Capture dragstart before the tree selects the row so selection sees the drag flag.
  useEffect(() => {
    const panel = panelRef.current;
    if (panel === null) {
      return;
    }
    const handleDragStart = (event: DragEvent) => dragMention.handleDragStart(event);
    const handleDragEnd = () =>
      dragMention.handleDragEnd((path) => model.getItem(path)?.deselect());
    panel.addEventListener("dragstart", handleDragStart, true);
    panel.addEventListener("dragend", handleDragEnd);
    return () => {
      panel.removeEventListener("dragstart", handleDragStart, true);
      panel.removeEventListener("dragend", handleDragEnd);
    };
  }, [dragMention, model]);
  const { searchInputRef, focusTree } = useFileTreeKeyboard({
    panelRef,
    model,
    keybindings,
    selectedPath,
    directoryPaths,
    expandableDirectoryPaths,
    canExpandAll: !hostFolder,
    setAllExpanded,
    onSearchValueChange: handleSearchValueChange,
    onRefresh: handleRefresh,
    copyTreePaths,
    treeActions,
  });
  const expandToggleCommand =
    expandAll || allDirectoriesExpanded ? "files.collapseAll" : "files.expandAll";
  const expandToggleShortcut = fileViewShortcutLabel(keybindings, expandToggleCommand);

  return (
    <div
      ref={panelRef}
      className="flex min-h-0 flex-1 flex-col bg-background"
      data-file-browser-panel={`${environmentId}:${cwd}`}
      data-glass-layer
      onWheel={stopFollowingReveal}
      onPointerDown={stopFollowingReveal}
      onTouchStart={stopFollowingReveal}
      onKeyDown={stopFollowingReveal}
    >
      <div
        className="flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border/60 bg-background px-2 in-data-[preview-panel-mode=inline]:mb-1 in-data-[preview-panel-mode=inline]:h-9 in-data-[preview-panel-mode=inline]:min-h-9 in-data-[preview-panel-mode=inline]:border-b-transparent"
        data-surface-subheader
      >
        <RefreshFilesButton
          isPending={isPending}
          onRefresh={handleRefresh}
          shortcut={fileViewShortcutLabel(keybindings, "files.refresh")}
        />
        {canCreateFolder ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("files.newFolder.button")}
                  aria-expanded={newFolderParent !== null}
                  data-files-new-folder
                  onClick={() =>
                    setNewFolderParent((open) => (open === null ? newFolderFromSelection() : null))
                  }
                />
              }
            >
              <FolderPlusIcon className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup>{t("files.newFolder.button")}</TooltipPopup>
          </Tooltip>
        ) : null}
        <span className="flex-1" />
        {directoryPaths.length > 0 && !hostFolder ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost"
                  aria-label={
                    expandAll || allDirectoriesExpanded
                      ? gt("Collapse all folders")
                      : gt("Expand all folders")
                  }
                  onClick={toggleAllDirectories}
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
              {expandAll || allDirectoriesExpanded
                ? gt("Collapse all folders")
                : gt("Expand all folders")}
              {expandToggleShortcut ? (
                <span className="ms-2 text-muted-foreground">{expandToggleShortcut}</span>
              ) : null}
            </TooltipPopup>
          </Tooltip>
        ) : null}
        <FileShortcutsHelp />
        {headerTrailing}
      </div>
      <div className="flex shrink-0 items-center border-b border-border/60 px-2 pb-1">
        <FileSearchField
          name="project-files-search"
          ariaLabel={gt("Search {projectName} files", { projectName })}
          ref={searchInputRef}
          value={search.value}
          onValueChange={handleSearchValueChange}
          onClose={closeSearch}
          onFocusTree={focusTree}
        />
      </div>
      {canCreateFolder && newFolderParent !== null ? (
        <div className="shrink-0 border-b border-border/60">
          <NewFolderField
            key={newFolderParent}
            nested
            location={newFolderParent || projectName}
            onSubmit={createFolder}
            onCancel={() => setNewFolderParent(null)}
          />
        </div>
      ) : null}
      {error || pathSearch.error ? (
        <button
          type="button"
          onClick={handleRefresh}
          className="p-4 text-left text-xs leading-relaxed text-destructive"
        >
          {gt("{error} Click to retry.", { error: error ?? pathSearch.error ?? "" })}
        </button>
      ) : null}
      {gitStatusPartial ? (
        <div className="px-3 py-1 text-xs text-muted-foreground">{t("files.gitStatusPartial")}</div>
      ) : null}
      {query.trim() && pathSearch.truncated && !pathSearch.isPending ? (
        <div className="px-3 py-1 text-xs text-muted-foreground">
          {gt("More matches available. Refine your search.")}
        </div>
      ) : null}
      {(!ready || pathSearch.isPending) && (
        <div
          role="status"
          className={
            entries.length > 0 && !hasNoSearchMatches
              ? "sr-only"
              : "px-3 py-1 text-xs text-muted-foreground"
          }
        >
          {gt("Loading files…")}
        </div>
      )}
      {hasNoSearchMatches ? (
        ready && !isPending && !pathSearch.isPending && !error && !pathSearch.error ? (
          <div role="status" className="px-3 py-4 text-xs text-muted-foreground">
            {gt("No matching files.")}
          </div>
        ) : null
      ) : (
        <FileTree
          model={model}
          aria-label={gt("{projectName} files", { projectName })}
          className="min-h-0 flex-1 overflow-hidden"
          onClickCapture={(event) => {
            if (
              event.defaultPrevented ||
              event.button !== 0 ||
              event.ctrlKey ||
              event.metaKey ||
              event.shiftKey ||
              event.altKey ||
              dragMention.isDragInProgress()
            ) {
              return;
            }
            // Pierre emits no change for its sole selected row; read before the click to avoid double opens.
            const selected = model.getSelectedPaths();
            const path = selected.length === 1 ? selected[0] : undefined;
            if (!path || entryKindsRef.current.get(path) !== "file") return;
            const clickedSelectedRow = event.nativeEvent
              .composedPath()
              .some(
                (node) =>
                  node instanceof HTMLElement && node.getAttribute("data-item-path") === path,
              );
            if (!clickedSelectedRow) return;
            treeSelectionPathRef.current = path;
            onOpenFile(panelPath(path));
          }}
          style={pierreTreeStyle(resolvedTheme)}
          onPointerOver={titleClippedPierreTreeRow}
        />
      )}
    </div>
  );
}
