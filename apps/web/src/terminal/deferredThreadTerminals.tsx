// P14-4b entry diet: the terminal drawer and the panel/Space terminal view (PersistentThreadTerminals.tsx with
// ThreadTerminalDrawer and the Ghostty surface) are one chunk of their own. A thread draws them only while its terminal
// is open, and they draw terminals only once the host lists them, so nothing changes on screen while the chunk loads,
// except for a drawer that is already open when the page starts: main.tsx loads the chunk with the start route then
// (preloadStartTerminals), so the first frame draws that drawer as before, and so do restored Space terminal panes, whose
// terminals then start listing as before. The drawer and the panel are two deferred surfaces over that one chunk, each
// with its own loaded state, so the start preload settles both. Otherwise the chunk loads after the first frame with the
// other deferred surfaces (surfaces.shell.ts), and a drawer or pane mounted before that shows up when it arrives.
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { SPACES_STORAGE_KEY } from "../mux/spacesStorageKey.ts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import type { UiState } from "../ui-state/uiState.ts";
import type { PersistentThreadTerminalDrawer, PersistentThreadTerminalPanelProps } from "../components/PersistentThreadTerminals";

const loadTerminals = () => import("../components/PersistentThreadTerminals");

/** A thread's terminal drawer: nothing until the chunk is there, the retry notice in its place when it did not load. */
export const DeferredPersistentThreadTerminalDrawer = deferredSurface<ComponentProps<typeof PersistentThreadTerminalDrawer>>(
  () => loadTerminals().then((m) => m.PersistentThreadTerminalDrawer),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

/** A right-panel terminal tab or a Space terminal pane. */
export const DeferredPersistentThreadTerminalPanel = deferredSurface<PersistentThreadTerminalPanelProps>(
  () => loadTerminals().then((m) => m.PersistentThreadTerminalPanel),
  { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> },
);

/** Whether the threads screen draws a terminal on its first frame: the start thread's drawer is open in the persisted
 * terminal state, or a restored Space holds a terminal pane (the Spaces store serializes entities as JSON). */
export function startDrawsTerminals(state: Pick<UiState, "mode" | "threadId">): boolean {
  if (state.mode !== "threads") return false;
  return startThreadDrawerOpen(state.threadId) || restoredSpaceHoldsTerminal();
}

function startThreadDrawerOpen(threadId: UiState["threadId"]): boolean {
  if (!threadId) return false;
  try {
    // Before the first render: a persisted thread id that is not a valid ThreadId only means no preload.
    const byThread = useTerminalUiStateStore.getState().terminalUiStateByThreadKey;
    return byThread[scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)))]?.terminalOpen === true;
  } catch {
    return false;
  }
}

function restoredSpaceHoldsTerminal(): boolean {
  try {
    return localStorage.getItem(SPACES_STORAGE_KEY)?.includes('"kind":"terminal"') ?? false;
  } catch {
    // Storage that cannot be read restores no Space.
    return false;
  }
}

/** Loads the terminal chunk with the start route when its first frame draws a terminal (null otherwise), and marks both
 * the drawer and the panel loaded, so a restored thread drawer or Space pane draws in its first render. */
export function preloadStartTerminals(state: Pick<UiState, "mode" | "threadId">): Promise<void> | null {
  if (!startDrawsTerminals(state)) return null;
  return Promise.all([DeferredPersistentThreadTerminalDrawer.preload(), DeferredPersistentThreadTerminalPanel.preload()]).then(() => undefined);
}
