// GOAT 2 Files tab (lane P3-F; PRD part3/files.md "트리는 패널 오른쪽 끝" and decision 8). v1 kept the tree (`files`)
// and a file (`file`) in separate tabs (rightPanelStore.ts:23-33); GOAT 2 puts both in one tab: the file on the left,
// next to the chat, and v1's tree (the lifted FileBrowserPanel, unchanged) at the panel's right edge, 216px wide with a
// 0.5px line on its left (Paper F1 `5TZ-2`). Below 480px of panel width the tree folds away by itself; opening or
// closing it by hand is remembered per tab and wins over the width rule.
// The file viewer is the next P3-F slice; until it lands the left side names the picked file and says the viewer is
// planned (structure/60_planned.md `panel-files`).
import { useEffect, useRef, useState } from "react";

import FileBrowserPanel from "../../../components/files/FileBrowserPanel";
import { PanelRightIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Planned } from "../../../../planned/Planned.tsx";
import { PLANNED } from "../../../../planned/registry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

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

export function V1FilesSurface({ cwd, surfaceId }: { readonly cwd: string; readonly surfaceId: string }) {
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [narrow, setNarrow] = useState(false);
  const [choice, setChoice] = useState(() => readChoice(surfaceId));
  const [selected, setSelected] = useState<{ path: string; revealId: number } | null>(null);
  useEffect(() => setChoice(readChoice(surfaceId)), [surfaceId]);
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
  return (
    <div ref={rootRef} data-files-surface className="flex min-h-0 min-w-0 flex-1 flex-row">
      <section data-files-viewer className="flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="flex h-10 min-h-10 shrink-0 items-center gap-2 border-b border-border/60 px-3">
          <span className="min-w-0 flex-1 truncate text-sm text-foreground" title={selected?.path}>
            {selected ? selected.path : <span className="text-muted-foreground">{projectName}</span>}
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
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
          {selected ? (
            <>
              <Planned id="panel-files" />
              <p className="max-w-xs text-muted-foreground text-sm">{PLANNED["panel-files"].what}</p>
            </>
          ) : (
            <p className="max-w-xs text-muted-foreground text-sm">Pick a file in the tree to open it here.</p>
          )}
        </div>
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
            onOpenFile={(path) => setSelected((previous) => ({ path, revealId: (previous?.revealId ?? 0) + 1 }))}
            workspaceMutationId={null}
          />
        </aside>
      ) : null}
    </div>
  );
}
