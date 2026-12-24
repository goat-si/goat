// Opens what a person clicked in a thread's right panel. Where this window cannot show that panel the click still lands
// somewhere: a workspace file or a turn's diff in its own window (a browser tab on the web), anything else in the thread
// itself with the tab open (a new browser tab on the web, the main window on Desktop). Web links have their own
// fallback, the system browser (browser/useOpenLink.ts).
import type { RunId, ScopedThreadRef } from "@goat2/contracts";
import { closeReservedTab, type ReservedTab } from "../auth/browserTab.ts";
import { threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { isValidSurfaceTargetPath, openThreadInNewTab, popOutSurface } from "../popout/surfacePopout.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { canShowRightPanel, rightPanelHost } from "./panelHost.ts";

type PanelStore = ReturnType<typeof useRightPanelStore.getState>;

/** `open` writes the tab under `ref`; the panel, or the thread elsewhere, then shows it. */
export function openPanelTab(ref: ScopedThreadRef, open: (store: PanelStore) => void, into?: ReservedTab | null): void {
  const shown = canShowRightPanel(ref);
  open(useRightPanelStore.getState());
  const host = rightPanelHost();
  if (shown) {
    // The person opened this thread here while the tab waited for its file.
    closeReservedTab(into ?? null);
    host?.reveal();
  }
  else if (threadPopoutsBridge() === null) openThreadInNewTab(ref.threadId, { panel: true, into });
  else host?.openThread(ref);
}

/** A file or folder; `into` is a browser tab already opened for it. Only a path inside the workspace has a window of its own (isValidSurfaceTargetPath). */
export function openFileTab(ref: ScopedThreadRef, path: string, line?: number, into?: ReservedTab | null): void {
  if (canShowRightPanel(ref) || !isValidSurfaceTargetPath(path)) {
    openPanelTab(ref, (store) => store.openFile(ref, path, line), into);
    return;
  }
  void popOutSurface({ surface: "file", threadKey: ref.threadId, targetPath: path, line, asTab: true, into });
}

/** The Changes tab, for the panel's thread or `sourceThreadId`; `turn` is what to show where the tab is a window. */
export function openDiffTab(
  ref: ScopedThreadRef,
  sourceThreadId: string | undefined,
  turn: { readonly runId: RunId; readonly filePath?: string | undefined } | null,
): void {
  if (canShowRightPanel(ref) || turn === null) {
    openPanelTab(ref, (store) => store.openDiff(ref, sourceThreadId));
    return;
  }
  void popOutSurface({ surface: "diff", threadKey: sourceThreadId ?? ref.threadId, diffScope: "turn", turnId: turn.runId, targetPath: turn.filePath, asTab: true });
}
