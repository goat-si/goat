// GOAT 2 Files tab (lane P3-F / Wave 2C; PRD part3/files.md "트리는 패널 오른쪽 끝" and decision 8).
// Shows the file viewer on the left (reading workspace files through `workspace_read_file` with optional line
// highlight when opened from MarkdownFileLink) and v1's FileBrowserPanel tree at the right edge (216px wide).
import { useEffect, useRef, useState } from "react";

import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import FileBrowserPanel from "../../../components/files/FileBrowserPanel";
import { PanelRightIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { resolveSafeWorkspaceRelativePath } from "../timeline/assetUrl.ts";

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

type FileReadState =
  | { readonly kind: "idle" }
  | { readonly kind: "loading"; readonly path: string }
  | { readonly kind: "ready"; readonly path: string; readonly contents: string; readonly truncated: boolean }
  | { readonly kind: "error"; readonly path: string; readonly message: string };

export function V1FilesSurface({
  cwd,
  surfaceId,
  initialPath,
  initialLine,
  initialRevealId,
}: {
  readonly cwd: string;
  readonly surfaceId: string;
  readonly initialPath?: string | null | undefined;
  readonly initialLine?: number | null | undefined;
  readonly initialRevealId?: number | undefined;
}) {
  const client = useOptionalHostClient();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const [narrow, setNarrow] = useState(false);
  const [choice, setChoice] = useState(() => readChoice(surfaceId));
  const [selected, setSelected] = useState<{ path: string; line: number | null; revealId: number } | null>(() =>
    initialPath ? { path: initialPath, line: initialLine ?? null, revealId: initialRevealId ?? 1 } : null,
  );
  const [fileState, setFileState] = useState<FileReadState>({ kind: "idle" });
  const selectedPath = selected?.path ?? null;
  const selectedLine = selected?.line ?? null;
  const selectedRevealId = selected?.revealId ?? 0;

  useEffect(() => setChoice(readChoice(surfaceId)), [surfaceId]);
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

  useEffect(() => {
    if (!selectedPath) {
      setFileState({ kind: "idle" });
      return;
    }
    if (!client) {
      setFileState({ kind: "error", path: selectedPath, message: "Not connected to the host." });
      return;
    }
    const safePath = resolveSafeWorkspaceRelativePath(selectedPath, cwd);
    if (!safePath) {
      setFileState({ kind: "error", path: selectedPath, message: "This path is outside the workspace." });
      return;
    }
    let cancelled = false;
    setFileState({ kind: "loading", path: safePath });
    void client
      .command({ type: "workspace_read_file", cwd, relativePath: safePath })
      .then((result) => {
        if (cancelled) return;
        if (!result.ok || !result.value?.workspaceFile) {
          setFileState({
            kind: "error",
            path: safePath,
            message: result.error?.message ?? "Could not read this file.",
          });
          return;
        }
        const wf = result.value.workspaceFile;
        setFileState({
          kind: "ready",
          path: wf.relativePath || safePath,
          contents: wf.contents,
          truncated: wf.truncated,
        });
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setFileState({
            kind: "error",
            path: safePath,
            message: error instanceof Error ? error.message : "Could not read this file.",
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [client, cwd, selectedPath]);

  const readyPath = fileState.kind === "ready" ? fileState.path : null;
  useEffect(() => {
    if (readyPath === null || selectedLine === null) return;
    const container = contentRef.current;
    if (!container) return;
    const lineEl = container.querySelector<HTMLElement>(`[data-file-line="${selectedLine}"]`);
    if (lineEl && typeof lineEl.scrollIntoView === "function") {
      lineEl.scrollIntoView({ block: "center" });
    }
  }, [readyPath, selectedLine, selectedRevealId]);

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
  const lines = fileState.kind === "ready" ? fileState.contents.split("\n") : null;

  return (
    <div ref={rootRef} data-files-surface className="flex min-h-0 min-w-0 flex-1 flex-row">
      <section data-files-viewer className="flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="flex h-10 min-h-10 shrink-0 items-center gap-2 border-b border-border/60 px-3">
          <span className="min-w-0 flex-1 truncate font-mono text-xs text-foreground" title={selected?.path}>
            {selected ? (
              <>
                {selected.path}
                {selected.line ? <span className="text-muted-foreground">:{selected.line}</span> : null}
              </>
            ) : (
              <span className="font-sans text-sm text-muted-foreground">{projectName}</span>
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
        {!selected ? (
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
            <p className="max-w-xs text-muted-foreground text-sm">Pick a file in the tree to open it here.</p>
          </div>
        ) : fileState.kind === "loading" ? (
          <div className="flex min-h-0 flex-1 items-center justify-center px-6 text-muted-foreground text-sm">
            Loading {selected.path}…
          </div>
        ) : fileState.kind === "error" ? (
          <div role="alert" className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
            <p className="max-w-xs text-muted-foreground text-sm">{fileState.message}</p>
          </div>
        ) : lines ? (
          <div ref={contentRef} data-files-content="" className="min-h-0 flex-1 overflow-auto bg-background p-3 font-mono text-xs leading-5">
            {lines.map((lineText, idx) => {
              const lineNo = idx + 1;
              const highlighted = selected.line === lineNo;
              return (
                <div
                  key={lineNo}
                  data-file-line={lineNo}
                  data-highlighted={highlighted ? "true" : undefined}
                  className={
                    highlighted
                      ? "flex gap-3 rounded bg-accent/70 px-1.5"
                      : "flex gap-3 px-1.5"
                  }
                >
                  <span className="w-9 shrink-0 select-none text-right text-muted-foreground/70 tabular-nums">
                    {lineNo}
                  </span>
                  <span className="min-w-0 flex-1 whitespace-pre-wrap break-all text-foreground">
                    {lineText || " "}
                  </span>
                </div>
              );
            })}
            {fileState.kind === "ready" && fileState.truncated ? (
              <div className="mt-2 px-1.5 text-muted-foreground text-xs">
                File preview truncated by host size limit.
              </div>
            ) : null}
          </div>
        ) : null}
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
            onOpenFile={(path) => setSelected((previous) => ({ path, line: null, revealId: (previous?.revealId ?? 0) + 1 }))}
            workspaceMutationId={null}
          />
        </aside>
      ) : null}
    </div>
  );
}
