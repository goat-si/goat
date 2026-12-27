import { useWebT } from "../i18n/index";
// GOAT 2 Files tab (lane P3-F; PRD part3/files.md "트리는 패널 오른쪽 끝" and decision 8). v1 kept the tree (`files`)
// and a file (`file`) in separate tabs (rightPanelStore.ts:23-33); GOAT 2 puts both in one tab: the file on the left,
// next to the chat, and v1's tree (the lifted FileBrowserPanel, unchanged) at the panel's right edge, 216px wide with a
// 0.5px line on its left (Paper F1 `5TZ-2`). Below 480px of panel width the tree folds away by itself; opening or
// closing it by hand is remembered per tab and wins over the width rule.
// The picked file opens on the left in v1's FilePreviewPanel (lifted unchanged: text and code, Markdown, large files
// paged from the host, images and PDF through host asset URLs).
import { lazy, Suspense, useEffect, useRef, useState, type DragEvent as ReactDragEvent } from "react";
import { useLatestRef } from "../lib/useLatest.ts";

import FileBrowserPanel from "../components/files/FileBrowserPanel";
import { FileSurfaceLoading } from "../components/files/fileSurfaceChrome";
import { HintTooltip } from "../HintTooltip.tsx";

// The viewer (and its source, Markdown, PDF and large-file workers) loads when a file is first opened, not with the panel.
const FilePreviewPanel = lazy(
  () => import("../components/files/FilePreviewPanel"),
);
import { FileIcon, PanelRightIcon } from "../components/solar";
import "../motion/microMotion.css";
import { Button } from "../components/ui/button";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";

import {
  hasDesktopFileDrag,
  registerOpenFileInThreadHandler,
  startDesktopFileDrag,
} from "../desktop/useDesktopBridges.ts";
import { useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { findThreadCard } from "../host/threadIdentity.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { observeResize } from "../lib/observeResize";
import { useRightPanelStore } from "../rightPanelStore";
import { ThreadComposerHandleProvider } from "../composerHandleContext";
import { useDesktopAvailableEditors } from "../state/shell";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useResolvedKeybindings } from "../keybindingsStore";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import { isAbsoluteWorkspacePath } from "@goat2/client/workspace-file-read";
import { FilesRootSwitcher } from "./FilesRootSwitcher";
import {
  browsePathsEqual,
  folderDisplayName,
  isHostFilePath,
  isPathInsideBrowseRoot,
  joinSubdirRelativePath,
  relativeSubdirWithinWorkspace,
  setFilesBrowseRoot,
  stripSelectedPathForRoot,
  useFilesBrowseRoot,
} from "./filesBrowseRoot";
import { createWorkspaceFolder, registerFilesThread, setGoat2FilesClient, useWorkspaceMutationRevision } from "./hostFiles";
import { ChatMarkdownVisualScopeContext } from "../components/chat/chatMarkdownVisualScope";

registerOpenFileInThreadHandler(({ threadId, relativePath }) => {
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const store = useRightPanelStore.getState();
  if (relativePath) {
    store.openFile(ref, relativePath);
  } else {
    store.open(ref, "files");
  }
});

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABS_RE = /^[A-Za-z]:[\\/]/;

function isAbsoluteWorkspaceRoot(rawCwd: string): boolean {
  const trimmed = rawCwd.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_RE.test(trimmed)) return false;
  if (WINDOWS_DRIVE_ABS_RE.test(trimmed)) return true;
  return trimmed.startsWith("/") && !trimmed.startsWith("//");
}

function normalizeSlashes(value: string): string {
  const replaced = value.replaceAll("\\", "/");
  if (/^[A-Za-z]:\/+$/.test(replaced)) return `${replaced.slice(0, 2)}/`;
  return replaced.length > 1 ? replaced.replace(/\/+$/, "") : replaced;
}

/**
 * Resolves a workspace-relative file path against an absolute workspace root (`cwd`), rejecting
 * relative/empty roots, absolute or `~` targets, trailing directory slashes, control characters,
 * or any `..`/dot-only traversal segment that could escape `cwd`.
 */
export function resolveContainedWorkspaceFilePath(cwd: string, relativePath: string): string | null {
  if (!isAbsoluteWorkspaceRoot(cwd)) return null;
  const trimmed = relativePath.trim();
  if (
    trimmed.length === 0 ||
    CONTROL_CHAR_RE.test(trimmed) ||
    trimmed.startsWith("/") ||
    trimmed.startsWith("\\") ||
    trimmed.startsWith("~") ||
    trimmed.endsWith("/") ||
    trimmed.endsWith("\\") ||
    /^[A-Za-z]:/.test(trimmed)
  ) {
    return null;
  }
  const rawSegments = trimmed.split(/[\\/]/);
  const safeSegments: string[] = [];
  for (const segment of rawSegments) {
    if (segment === "" || segment === ".") continue;
    if (/^[. ]+$/.test(segment) && (segment.match(/\./g)?.length ?? 0) >= 2) {
      return null;
    }
    safeSegments.push(segment);
  }
  if (safeSegments.length === 0) return null;

  const normalizedCwd = normalizeSlashes(cwd.trim());
  const prefix = normalizedCwd.endsWith("/") ? normalizedCwd : `${normalizedCwd}/`;
  const resolved = `${prefix}${safeSegments.join("/")}`;
  if (!resolved.startsWith(prefix) || resolved === normalizedCwd) {
    return null;
  }
  return WINDOWS_DRIVE_ABS_RE.test(cwd.trim()) ? resolved.replaceAll("/", "\\") : resolved;
}

function extractDraggedTreeItemPath(event: DragEvent): string | null {
  const pathNodes = typeof event.composedPath === "function" ? event.composedPath() : [];
  for (const node of pathNodes) {
    if (typeof node !== "object" || node === null) continue;
    const getAttribute = (node as { getAttribute?: (name: string) => string | null }).getAttribute;
    if (typeof getAttribute !== "function") continue;
    const itemPath = getAttribute.call(node, "data-item-path");
    if (itemPath) return itemPath;
  }
  const target = event.target instanceof Element ? event.target.closest("[data-item-path]") : null;
  return target?.getAttribute("data-item-path") ?? null;
}

export const FILES_TREE_WIDTH = 216;
export const FILES_TREE_FOLD_BELOW = 480;
const treeChoiceKey = (surfaceId: string) => `goat2:files-tree:${surfaceId}`;

function readChoice(surfaceId: string): "open" | "closed" | null {
  try {
    const value = localStorage.getItem(treeChoiceKey(surfaceId));
    return value === "open" || value === "closed" ? value : null;
  } catch {
    return null;
  }
}

function isFilesSurfaceVisible(element: HTMLElement | null): boolean {
  if (!element || !element.isConnected) return false;
  if (element.closest("[hidden], [inert], [aria-hidden='true']") !== null) return false;
  const style = typeof window !== "undefined" ? window.getComputedStyle(element) : null;
  if (style && (style.display === "none" || style.visibility === "hidden")) return false;
  return true;
}

function hasExternalBlockingDialog(root: HTMLElement): boolean {
  const dialogs = document.querySelectorAll<HTMLElement>('[role="dialog"], [role="alertdialog"]');
  for (const dialog of dialogs) {
    if (dialog.hasAttribute("hidden")) continue;
    if (dialog.contains(root)) continue;
    return true;
  }
  return false;
}

export function V1FilesSurface({
  cwd,
  surfaceId,
  threadRef,
  visible = true,
  initialPath,
  initialLine,
  initialRevealId,
}: {
  readonly cwd: string;
  readonly surfaceId: string;
  readonly threadRef: ScopedThreadRef;
  readonly visible?: boolean | undefined;
  /** A file to open at a line (Wave 2C: a MarkdownFileLink opens the Files tab on it). */
  readonly initialPath?: string | null | undefined;
  readonly initialLine?: number | null | undefined;
  readonly initialRevealId?: number | undefined;
}) {
  const t = useWebT();
  const client = useClient();
  const remoteMachine = useRemoteThreadMachine(threadRef.threadId);
  const isRemote = remoteMachine !== null;
  const threadWorkspace = useCardsSelector(
    (s) => findThreadCard(s.state.cards, threadRef.threadId)?.workspace ?? null,
    Object.is,
  );
  const projectRoot =
    typeof threadWorkspace?.root === "string" && threadWorkspace.root.trim().length > 0
      ? threadWorkspace.root.trim()
      : null;
  const isWorktree =
    threadWorkspace?.mode === "worktree" ||
    (typeof threadWorkspace?.worktreePath === "string" &&
      threadWorkspace.worktreePath.trim().length > 0);
  const rootScopeKey = `${threadRef.threadId}::${surfaceId}::${cwd}`;
  const browseRootOverride = useFilesBrowseRoot(rootScopeKey);
  const activeRoot =
    browseRootOverride !== null && !browsePathsEqual(browseRootOverride, cwd)
      ? browseRootOverride
      : cwd;
  const subRel = relativeSubdirWithinWorkspace(cwd, activeRoot);
  const isCustomRoot = subRel !== "";
  const isExternalRoot = subRel === null;
  const activeRootName = folderDisplayName(activeRoot);
  const keybindings = useResolvedKeybindings();
  const { editors: desktopAvailableEditors } = useDesktopAvailableEditors();
  const availableEditors = isRemote ? [] : desktopAvailableEditors;
  const canDragFile = !isRemote && !isExternalRoot && hasDesktopFileDrag();
  // The host client and this thread's folder for the viewer's reads, saves and asset URLs (seam/state/projects.ts,
  // seam/assets/assetUrls.ts). Installed while rendering: v1's file atoms start the first read while the viewer (a
  // child) renders, before any effect of this component, insertion effects included (tried: the file-link browser
  // test then reads through the previous client). Both writes are idempotent; a render React discards can leave this
  // thread mapped to the folder it rendered with until the next mount, which only names the thread's own workspace.
  // The effect forgets the folder on unmount.
  setGoat2FilesClient(client);
  registerFilesThread(threadRef.threadId, cwd);
  useEffect(
    () => registerFilesThread(threadRef.threadId, cwd),
    [threadRef.threadId, cwd],
  );
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const rootRef = useRef<HTMLDivElement | null>(null);
  const treeAsideRef = useRef<HTMLElement | null>(null);
  const [narrow, setNarrow] = useState(false);
  const [choice, setChoice] = useState(() => readChoice(surfaceId));
  const [selected, setSelected] = useState<{
    path: string;
    line: number | null;
    revealId: number;
    folderTrail?: string;
  } | null>(() =>
    initialPath ? { path: initialPath, line: initialLine ?? null, revealId: initialRevealId ?? 1 } : null,
  );
  const [choiceSurfaceId, setChoiceSurfaceId] = useState(surfaceId);
  if (choiceSurfaceId !== surfaceId) {
    setChoiceSurfaceId(surfaceId);
    setChoice(readChoice(surfaceId));
  }
  // A Markdown file link opens this tab on a file and line (Wave 2C); each new link click bumps initialRevealId.
  const [revealSource, setRevealSource] = useState({ path: initialPath, line: initialLine, revealId: initialRevealId });
  if (revealSource.path !== initialPath || revealSource.line !== initialLine || revealSource.revealId !== initialRevealId) {
    setRevealSource({ path: initialPath, line: initialLine, revealId: initialRevealId });
    if (initialPath) {
      setSelected({ path: initialPath, line: initialLine ?? null, revealId: initialRevealId ?? 1 });
      if (isCustomRoot && !isHostFilePath(initialPath) && !isPathInsideBrowseRoot(initialPath, activeRoot, subRel)) {
        queueMicrotask(() => setFilesBrowseRoot(rootScopeKey, null));
      }
    }
  }
  const treeOpen = choice === null ? !narrow : choice === "open";
  // The tree toggle is the last control of the Files header row (owner 2026-12-07): in the tree's header while the
  // tree is open, in the file header while it is hidden. Toggling moves it, so focus follows it to its new place.
  const refocusToggleRef = useRef(false);
  const toggleTree = () => {
    const next = treeOpen ? "closed" : "open";
    const active = document.activeElement;
    refocusToggleRef.current =
      active instanceof Element &&
      active.hasAttribute("data-files-tree-toggle") &&
      rootRef.current?.contains(active) === true;
    // When collapsing the tree while focus is inside it, move focus to the Files root so inert doesn't drop focus to body.
    if (
      next === "closed" &&
      document.activeElement instanceof Element &&
      treeAsideRef.current?.contains(document.activeElement)
    ) {
      rootRef.current?.focus({ preventScroll: true });
    }
    setChoice(next);
    try {
      localStorage.setItem(treeChoiceKey(surfaceId), next);
    } catch {
      // Storage full or blocked: the choice lasts for this view only.
    }
  };
  const toggleTreeRef = useLatestRef(toggleTree);
  // oxlint-disable-next-line goat/react-effect-budget -- registers Mod+\ shortcut scoped to the Files surface so global Cmd+\ still toggles the right panel when focus is elsewhere
  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || (!event.metaKey && !event.ctrlKey && isImeComposingEvent(event))) return;
      const mod = (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey;
      if (!mod || (event.key !== "\\" && event.code !== "Backslash")) return;
      const root = rootRef.current;
      if (!root || !isFilesSurfaceVisible(root)) return;
      const target = event.target instanceof Element ? event.target : null;
      const activeElement = document.activeElement instanceof Element ? document.activeElement : null;
      // Only intercept Mod+\ when focus/target is inside the Files surface; otherwise let the global right-panel toggle win.
      const inFilesSurface =
        (target !== null && root.contains(target)) ||
        (activeElement !== null && root.contains(activeElement));
      if (!inFilesSurface) return;
      if (
        target?.closest(
          "[data-keybinding-capture], [data-terminal-surface], .xterm, [data-ghostty-terminal], [data-terminal-focus]",
        )
      ) {
        return;
      }
      if (hasExternalBlockingDialog(root)) return;
      event.preventDefault();
      event.stopPropagation();
      toggleTreeRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [visible]);
  const projectName = activeRootName;
  const handleSelectBrowseRoot = (nextRoot: string) => {
    setFilesBrowseRoot(rootScopeKey, browsePathsEqual(nextRoot, cwd) ? null : nextRoot);
    setSelected(null);
  };
  const handleResetBrowseRoot = () => {
    setFilesBrowseRoot(rootScopeKey, null);
    setSelected(null);
  };
  const treeToggle = (
    <Button
      ref={(element: HTMLButtonElement | null) => {
        if (element && refocusToggleRef.current) {
          refocusToggleRef.current = false;
          element.focus({ preventScroll: true });
        }
      }}
      type="button"
      variant="ghost"
      size="icon-xs"
      aria-label={treeOpen ? t("files.hideTree") : t("files.showTree")}
      aria-pressed={treeOpen}
      aria-keyshortcuts="Meta+Backslash Control+Backslash"
      data-files-tree-toggle
      onClick={toggleTree}
    >
      <PanelRightIcon className="size-3.5" />
    </Button>
  );
  const openFile = (path: string) => {
    // When browsing a subfolder inside the workspace (`subRel`), keep opened files workspace-relative
    // so editing, Live WYSIWYG, disk watching, and drag stay enabled without falling into read-only host mode.
    const insideSub = subRel && isHostFilePath(path) ? stripSelectedPathForRoot(path, activeRoot, subRel) : null;
    const nextPath =
      subRel && insideSub
        ? (joinSubdirRelativePath(subRel, insideSub) ?? path)
        : path;
    setSelected((previous) => ({
      path: nextPath,
      line: null,
      revealId: (previous?.revealId ?? 0) + 1,
    }));
  };
  // v1 FilePreviewPanel breadcrumbs: a folder opens as a listing, keeping the trail back to the file it came from.
  const navigateFolder = (path: string, folderTrail: string) =>
    setSelected((previous) => ({
      path,
      line: null,
      revealId: (previous?.revealId ?? 0) + 1,
      folderTrail,
    }));
  const rootSwitcher = (
    <FilesRootSwitcher
      defaultCwd={cwd}
      activeRoot={activeRoot}
      isCustomRoot={isCustomRoot}
      projectRoot={projectRoot}
      isWorktree={isWorktree}
      threadId={threadRef.threadId}
      remoteMachine={remoteMachine}
      onSelectRoot={handleSelectBrowseRoot}
      onResetRoot={handleResetBrowseRoot}
      onOpenRoot={selected && isPathInsideBrowseRoot(selected.path, activeRoot, subRel)
        ? () => navigateFolder(subRel ?? activeRoot, selected.folderTrail ?? selected.path)
        : undefined}
    />
  );
  // The open file follows changes on disk (PRD part3/files.md change detection; v1 rereads only on its own workspace
  // mutations or Refresh). Its folder is watched like an open tree folder (the host shares one OS watch per folder);
  // a change there bumps the viewer's workspaceMutationId, v1's own "the workspace changed" signal, so the viewer
  // reads the file again (unsaved edits stay: v1's optimistic file wins) and images, PDFs and large-file pages load
  // again. Bursts reread once.
  const selectedPath = selected?.path ?? null;
  const [diskRevision, setDiskRevision] = useState(0);
  useEffect(() => {
    if (
      isExternalRoot ||
      selectedPath === null ||
      isAbsoluteWorkspacePath(selectedPath) ||
      isHostFilePath(selectedPath)
    ) {
      return;
    }
    const cut = selectedPath.lastIndexOf("/");
    const folder = cut < 0 ? "" : selectedPath.slice(0, cut);
    let timer: ReturnType<typeof setTimeout> | null = null;
    const watch = client.watchWorkspace(
      cwd,
      [folder],
      (frame) => {
        if (frame.type !== "workspace_changed") return;
        if (!frame.overflow && !frame.directories.includes(folder)) return;
        if (timer !== null) return;
        timer = setTimeout(() => {
          timer = null;
          setDiskRevision((value) => value + 1);
        }, 150);
      },
      { threadId: threadRef.threadId },
    );
    return () => {
      if (timer !== null) clearTimeout(timer);
      watch.close();
    };
  }, [client, cwd, isExternalRoot, selectedPath, threadRef.threadId]);
  const workspaceMutationRevision = useWorkspaceMutationRevision(
    null,
    cwd,
    remoteMachine ? { threadId: threadRef.threadId, machine: remoteMachine } : null,
  );
  const viewerMutationId = diskRevision === 0 ? null : "disk-" + diskRevision;
  const treeMutationId =
    workspaceMutationRevision > 0 || diskRevision > 0
      ? `m${workspaceMutationRevision}:d${diskRevision}`
      : null;
  const markPending = (path: string, isPending: boolean) =>
    setPending((previous) => {
      if (previous.has(path) === isPending) return previous;
      const next = new Set(previous);
      if (isPending) next.add(path);
      else next.delete(path);
      return next;
    });
  // Intercept file tree drags in native capture phase BEFORE FileBrowserPanel's own capture dragstart
  // listener runs, so taking over with OS native startFileDrag never wedges dragMention.isDragInProgress().
  const attachTree = (aside: HTMLElement | null) => {
    treeAsideRef.current = aside;
    if (!aside || !treeOpen || isRemote || isExternalRoot) return;
    const onNativeTreeDragStart = (event: DragEvent) => {
      if (isRemote || isExternalRoot || !hasDesktopFileDrag()) return;
      const rawItemPath = extractDraggedTreeItemPath(event);
      if (!rawItemPath) return;
      const workspaceRelPath = subRel ? joinSubdirRelativePath(subRel, rawItemPath) : rawItemPath;
      if (workspaceRelPath === null) return;
      const absPath = resolveContainedWorkspaceFilePath(cwd, workspaceRelPath);
      if (absPath === null) return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      void startDesktopFileDrag(absPath);
    };
    aside.addEventListener("dragstart", onNativeTreeDragStart, true);
    return () => {
      treeAsideRef.current = null;
      aside.removeEventListener("dragstart", onNativeTreeDragStart, true);
    };
  };

  const selectedDragPath =
    !isRemote && !isExternalRoot && selected
      ? resolveContainedWorkspaceFilePath(cwd, selected.path)
      : null;
  const handleSelectedFileDragStart = (event: ReactDragEvent<HTMLElement>) => {
    if (isRemote || !selectedDragPath || !hasDesktopFileDrag()) return;
    event.preventDefault();
    event.stopPropagation();
    void startDesktopFileDrag(selectedDragPath);
  };
  // v1's file state (projectFilesQueryState: unsaved edits, save sessions, reads) lives in appAtomRegistry; the
  // viewer must read the same registry, as the terminal, browser and details surfaces do. Without it an edit never
  // reached the viewer: each key looked like a change on disk and reset the editor, and in Markdown the editor
  // detached while it highlighted again, dropping focus after one key (Dev S14 f1 on 9c54a0d).
  // Only crossing the fold width re-renders; dragging the panel edge otherwise costs nothing here.
  const attachRoot = (element: HTMLDivElement | null) => {
    rootRef.current = element;
    if (element === null) return;
    const stop = observeResize(element, ([entry]) => {
      if (entry) setNarrow(entry.contentRect.width < FILES_TREE_FOLD_BELOW);
    });
    return () => {
      if (rootRef.current === element) rootRef.current = null;
      stop();
    };
  };
  return (
    <AppAtomRegistryProvider>
    <TimelineThreadContext.Provider value={threadRef.threadId}>
    <ThreadComposerHandleProvider threadId={threadRef.threadId}>
    <div
      ref={attachRoot}
      data-files-surface
      tabIndex={-1}
      className="flex min-h-0 min-w-0 flex-1 flex-row outline-none"
    >
      <section
        data-files-viewer
        className="flex min-h-0 min-w-0 flex-1 flex-col"
      >
        {!selected && (
          <div className="flex h-9.5 shrink-0 items-center gap-1.5 border-b border-border/60 px-2">
            {rootSwitcher}
            <HintTooltip label={isCustomRoot ? activeRoot : undefined}>
              <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
                {isCustomRoot ? activeRoot : ""}
              </span>
            </HintTooltip>
            {treeOpen ? null : treeToggle}
          </div>
        )}
        {selected ? (
          <div data-files-file data-goat-view-enter="" className="flex min-h-0 min-w-0 flex-1 flex-col">
            <Suspense fallback={<FileSurfaceLoading />}>
              {/* Live-html visuals in a Markdown preview are keyed by this tab and file, never by the text, so an edit
                  keeps them mounted and the same file in another tab keeps its own height slot. */}
              <ChatMarkdownVisualScopeContext value={`files:${threadRef.threadId}:${surfaceId}:${selected.path}`}>
                <FilePreviewPanel
                  environmentId={GOAT2_ENVIRONMENT_ID}
                  cwd={cwd}
                  projectName={projectName}
                  relativePath={selected.path}
                  threadRef={threadRef}
                  composerDraftTarget={threadRef}
                  keybindings={keybindings}
                  availableEditors={availableEditors}
                  openInShortcutEnabled={availableEditors.length > 0}
                  revealLine={selected.line}
                  revealRequestId={selected.revealId}
                  onOpenFile={openFile}
                  onNavigateFolder={navigateFolder}
                  folderTrail={selected.folderTrail}
                  onPendingChange={markPending}
                  selectedFilePending={pending.has(selected.path)}
                  workspaceMutationId={viewerMutationId}
                  leadingControl={rootSwitcher}
                  trailingControl={treeOpen ? null : treeToggle}
                  breadcrumbRoot={subRel ?? activeRoot}
                  selectedFileDragProps={selectedDragPath && canDragFile ? {
                    "data-files-drag-handle": selected.path,
                    draggable: true,
                    onDragStart: handleSelectedFileDragStart,
                  } : undefined}
                  hideExplorerBesideFile
                />
              </ChatMarkdownVisualScopeContext>
            </Suspense>
          </div>
        ) : (
          <div
            data-files-empty=""
            data-goat-view-enter=""
            className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2.5 px-6 text-center"
          >
            <span className="inline-flex size-9 items-center justify-center rounded-full border border-border bg-muted/30 text-muted-foreground">
              <FileIcon className="size-4" aria-hidden="true" />
            </span>
            <p className="max-w-xs text-muted-foreground text-sm">
              {t("files.pickInTree")}
            </p>
            {!treeOpen ? (
              <Button type="button" size="xs" variant="outline" data-files-empty-show-tree="" onClick={toggleTree}>
                {t("files.showTree")}
              </Button>
            ) : null}
          </div>
        )}
      </section>
      <aside
        ref={attachTree}
        data-files-tree
        data-files-tree-open={treeOpen ? "true" : "false"}
        aria-hidden={!treeOpen}
        inert={!treeOpen ? true : undefined}
        style={{ width: treeOpen ? FILES_TREE_WIDTH : 0 }}
        className={
          treeOpen
            ? "flex min-h-0 shrink-0 flex-col border-l-[0.5px] border-border"
            : "pointer-events-none invisible flex min-h-0 shrink-0 flex-col overflow-hidden border-l-0"
        }
      >
        <FileBrowserPanel
          key={`${surfaceId}:${activeRoot}`}
          environmentId={GOAT2_ENVIRONMENT_ID}
          cwd={activeRoot}
          workspaceRoot={cwd}
          hostFolder={isExternalRoot}
          {...(isCustomRoot ? { baseDirectory: subRel ?? activeRoot, disablePathSearch: true } : {})}
          projectName={projectName}
          selectedPath={stripSelectedPathForRoot(selected?.path ?? null, activeRoot, subRel)}
          selectedPathRevealId={selected?.revealId ?? 0}
          onOpenFile={openFile}
          workspaceMutationId={treeMutationId}
          headerTrailing={treeOpen ? treeToggle : undefined}
          {...(isExternalRoot
            ? {}
            : {
                onCreateFolder: async (relativePath: string) => {
                  const targetPath = subRel
                    ? joinSubdirRelativePath(subRel, relativePath)
                    : relativePath;
                  if (targetPath === null) {
                    return { error: t("files.newFolder.invalid") };
                  }
                  const created = await createWorkspaceFolder({
                    threadId: threadRef.threadId,
                    cwd,
                    relativePath: targetPath,
                    ...(remoteMachine ? { machine: remoteMachine } : {}),
                  });
                  if ("error" in created || !subRel) return created;
                  const prefix = `${subRel}/`;
                  const treeRelative = created.relativePath.startsWith(prefix)
                    ? created.relativePath.slice(prefix.length)
                    : created.relativePath;
                  return { relativePath: treeRelative };
                },
              })}
        />
      </aside>
    </div>
    </ThreadComposerHandleProvider>
    </TimelineThreadContext.Provider>
    </AppAtomRegistryProvider>
  );
}
