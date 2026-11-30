// GOAT 2 Files tab (lane P3-F; PRD part3/files.md "트리는 패널 오른쪽 끝" and decision 8). v1 kept the tree (`files`)
// and a file (`file`) in separate tabs (rightPanelStore.ts:23-33); GOAT 2 puts both in one tab: the file on the left,
// next to the chat, and v1's tree (the lifted FileBrowserPanel, unchanged) at the panel's right edge, 216px wide with a
// 0.5px line on its left (Paper F1 `5TZ-2`). Below 480px of panel width the tree folds away by itself; opening or
// closing it by hand is remembered per tab and wins over the width rule.
// The picked file opens on the left in v1's FilePreviewPanel (lifted unchanged: text and code, Markdown, large files
// paged from the host, images and PDF through host asset URLs).
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import FileBrowserPanel from "../../../components/files/FileBrowserPanel";
import { FileSurfaceLoading } from "../../../components/files/fileSurfaceChrome";

// The viewer (and its source, Markdown, PDF and large-file workers) loads when a file is first opened, not with the panel.
const FilePreviewPanel = lazy(
  () => import("../../../components/files/FilePreviewPanel"),
);
import { PanelRightIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import type { ScopedThreadRef } from "@goat/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";

import { useClient } from "../../../../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { registerFilesThread, setGoat2FilesClient } from "./hostFiles";

const NO_EDITORS: readonly never[] = [];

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

export function V1FilesSurface({
  cwd,
  surfaceId,
  threadRef,
  initialPath,
  initialLine,
  initialRevealId,
}: {
  readonly cwd: string;
  readonly surfaceId: string;
  readonly threadRef: ScopedThreadRef;
  /** A file to open at a line (Wave 2C: a MarkdownFileLink opens the Files tab on it). */
  readonly initialPath?: string | null | undefined;
  readonly initialLine?: number | null | undefined;
  readonly initialRevealId?: number | undefined;
}) {
  const client = useClient();
  // The host client and this thread's folder for the viewer's reads, saves and asset URLs (seam/state/projects.ts,
  // seam/assets/assetUrls.ts). Installed while rendering: v1's file atoms start the first read while the viewer (a
  // child) renders, before any effect of this component, insertion effects included (tried: the file-link browser
  // test then reads through the previous client). Both writes are idempotent; a render React discards can leave this
  // thread mapped to the folder it rendered with until the next mount, which only names the thread's own workspace.
  // The effect forgets the folder on unmount.
  setGoat2FilesClient(client);
  registerFilesThread(threadRef.threadId, cwd);
  useEffect(() => setGoat2FilesClient(client), [client]);
  useEffect(
    () => registerFilesThread(threadRef.threadId, cwd),
    [threadRef.threadId, cwd],
  );
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const rootRef = useRef<HTMLDivElement | null>(null);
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
  useEffect(() => setChoice(readChoice(surfaceId)), [surfaceId]);
  // A Markdown file link opens this tab on a file and line (Wave 2C); each new link click bumps initialRevealId.
  useEffect(() => {
    if (initialPath) {
      setSelected({ path: initialPath, line: initialLine ?? null, revealId: initialRevealId ?? 1 });
    }
  }, [initialPath, initialLine, initialRevealId]);
  useEffect(() => {
    const element = rootRef.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    // Only crossing the fold width re-renders; dragging the panel edge otherwise costs nothing here.
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setNarrow(entry.contentRect.width < FILES_TREE_FOLD_BELOW);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const treeOpen = choice === null ? !narrow : choice === "open";
  const toggleTree = () => {
    const next = treeOpen ? "closed" : "open";
    setChoice(next);
    try {
      localStorage.setItem(treeChoiceKey(surfaceId), next);
    } catch {
      // Storage full or blocked: the choice lasts for this view only.
    }
  };
  const projectName = cwd.split(/[\\/]/).findLast(Boolean) ?? cwd;
  const openFile = (path: string) =>
    setSelected((previous) => ({
      path,
      line: null,
      revealId: (previous?.revealId ?? 0) + 1,
    }));
  // v1 FilePreviewPanel breadcrumbs: a folder opens as a listing, keeping the trail back to the file it came from.
  const navigateFolder = (path: string, folderTrail: string) =>
    setSelected((previous) => ({
      path,
      line: null,
      revealId: (previous?.revealId ?? 0) + 1,
      folderTrail,
    }));
  // The open file follows changes on disk (PRD part3/files.md change detection; v1 rereads only on its own workspace
  // mutations or Refresh). Its folder is watched like an open tree folder (the host shares one OS watch per folder);
  // a change there bumps the viewer's workspaceMutationId, v1's own "the workspace changed" signal, so the viewer
  // reads the file again (unsaved edits stay: v1's optimistic file wins) and images, PDFs and large-file pages load
  // again. Bursts reread once.
  const selectedPath = selected?.path ?? null;
  const [diskRevision, setDiskRevision] = useState(0);
  useEffect(() => {
    if (selectedPath === null || selectedPath.startsWith("/") || selectedPath.startsWith("~")) return;
    const cut = selectedPath.lastIndexOf("/");
    const folder = cut < 0 ? "" : selectedPath.slice(0, cut);
    let timer: ReturnType<typeof setTimeout> | null = null;
    const watch = client.watchWorkspace(cwd, [folder], (frame) => {
      if (frame.type !== "workspace_changed") return;
      if (!frame.overflow && !frame.directories.includes(folder)) return;
      if (timer !== null) return;
      timer = setTimeout(() => {
        timer = null;
        setDiskRevision((value) => value + 1);
      }, 150);
    });
    return () => {
      if (timer !== null) clearTimeout(timer);
      watch.close();
    };
  }, [client, cwd, selectedPath]);
  const viewerMutationId = diskRevision === 0 ? null : "disk-" + diskRevision;
  const markPending = (path: string, isPending: boolean) =>
    setPending((previous) => {
      if (previous.has(path) === isPending) return previous;
      const next = new Set(previous);
      if (isPending) next.add(path);
      else next.delete(path);
      return next;
    });
  return (
    <div
      ref={rootRef}
      data-files-surface
      className="flex min-h-0 min-w-0 flex-1 flex-row"
    >
      <section
        data-files-viewer
        className="flex min-h-0 min-w-0 flex-1 flex-col"
      >
        <div className="flex h-10 min-h-10 shrink-0 items-center gap-2 border-b border-border/60 px-3">
          <span
            className="min-w-0 flex-1 truncate text-sm text-foreground"
            title={selected?.path}
          >
            {selected ? (
              selected.path
            ) : (
              <span className="text-muted-foreground">{projectName}</span>
            )}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={treeOpen ? "Hide file tree" : "Show file tree"}
            aria-pressed={treeOpen}
            data-files-tree-toggle
            onClick={toggleTree}
          >
            <PanelRightIcon className="size-3.5" />
          </Button>
        </div>
        {selected ? (
          <div data-files-file className="flex min-h-0 min-w-0 flex-1 flex-col">
            <Suspense fallback={<FileSurfaceLoading />}>
              <FilePreviewPanel
                environmentId={GOAT2_ENVIRONMENT_ID}
                cwd={cwd}
                projectName={projectName}
                relativePath={selected.path}
                threadRef={threadRef}
                composerDraftTarget={threadRef}
                keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
                availableEditors={NO_EDITORS}
                openInShortcutEnabled={false}
                revealLine={selected.line}
                revealRequestId={selected.revealId}
                onOpenFile={openFile}
                onNavigateFolder={navigateFolder}
                folderTrail={selected.folderTrail}
                onPendingChange={markPending}
                selectedFilePending={pending.has(selected.path)}
                workspaceMutationId={viewerMutationId}
              />
            </Suspense>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
            <p className="max-w-xs text-muted-foreground text-sm">
              Pick a file in the tree to open it here.
            </p>
          </div>
        )}
      </section>
      {treeOpen ? (
        <aside
          data-files-tree
          style={{ width: FILES_TREE_WIDTH }}
          className="flex min-h-0 shrink-0 flex-col border-l-[0.5px] border-border"
        >
          <FileBrowserPanel
            environmentId={GOAT2_ENVIRONMENT_ID}
            cwd={cwd}
            projectName={projectName}
            selectedPath={selected?.path ?? null}
            selectedPathRevealId={selected?.revealId ?? 0}
            onOpenFile={openFile}
            workspaceMutationId={null}
          />
        </aside>
      ) : null}
    </div>
  );
}
