// P14-4b entry diet: the terminal drawer and the panel/Space terminal view (PersistentThreadTerminals.tsx with
// ThreadTerminalDrawer and the Ghostty surface) are one chunk of their own. A thread draws them only while its terminal
// is open, and they draw terminals only once the host lists them, so nothing changes on screen while the chunk loads,
// except for a drawer that is already open when the page starts: main.tsx loads the chunk with the start route then
// (preloadOpenTerminals), so the first frame draws that drawer as before. Otherwise the chunk loads after the first frame
// with the other deferred surfaces (surfaces.ts), and a drawer or pane mounted before that shows up when it arrives.
import type { ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import type { PersistentThreadTerminalDrawer, PersistentThreadTerminalPanelProps } from "./PersistentThreadTerminals";

const loadTerminals = () => import("./PersistentThreadTerminals");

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

/** Whether a thread's terminal drawer is open in the persisted terminal state (the drawer the first frame may draw). */
export function anyTerminalDrawerOpen(): boolean {
  return Object.values(useTerminalUiStateStore.getState().terminalUiStateByThreadKey).some((state) => state.terminalOpen);
}

/** Loads the terminal chunk when a drawer is open at start (null otherwise), so the first frame can draw it. */
export function preloadOpenTerminals(): Promise<void> | null {
  return anyTerminalDrawerOpen() ? DeferredPersistentThreadTerminalDrawer.preload() : null;
}
