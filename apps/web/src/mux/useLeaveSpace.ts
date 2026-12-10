// Leaving a Space when the app opens a thread it does not show (palette, notification, history, New chat), MUX-2.
// Runs only when the open thread changes and reads the store as it is then: a layout change (detaching the focused
// pane) is not a navigation, and the stage moves the open thread to the next focused pane right after it.
import { useEffect } from "react";
import { activeSpace, spaceEntities } from "./spaces.ts";
import type { SpacesStore } from "./spacesStore.ts";

export function useLeaveSpaceOnOutsideOpen(store: SpacesStore, threadId: string | null, narrow: boolean): void {
  // ratchet-allow react-effect-hooks -- reacts to the app's open thread changing (a navigation outside the Space store)
  useEffect(() => {
    if (narrow) return;
    const space = activeSpace(store.getSnapshot().spaces);
    if (space === null) return;
    if (threadId === null || !spaceEntities(space).some((entity) => entity.threadKey === threadId)) store.showSingle();
  }, [store, threadId, narrow]);
}

