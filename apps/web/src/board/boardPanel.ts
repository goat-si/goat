// The thread board as the right panel's Board tab (Cycle 06): open, toggle and observe it. Kept out of
// rightPanelControls.ts, which the entry carries, so the board adds nothing to the entry bundle (check-entry-bundle.mjs).
import type { RightPanelLauncherSurface } from "../components/rightPanelSurfaceAvailability";
import { requestWorkspaceFocus } from "../lib/workspaceFocus";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";

/** Opens the thread's right panel on its Board tab (the #6059 join toast's Open board, the needs-you chip). */
export function openThreadBoard(threadId: string | null): void {
  useRightPanelStore.getState().open(rightPanelThreadRef(threadId), "board");
}

/** /board: shows the thread's Board tab, or closes the panel when the Board tab is already showing. Typed in the
 * composer, it keeps the composer focused (a user-opened panel otherwise takes focus, startWorkspaceFocus), so the
 * person keeps writing beside the board. */
export function toggleThreadBoard(threadId: string | null): void {
  useRightPanelStore.getState().toggle(rightPanelThreadRef(threadId), "board");
  requestWorkspaceFocus({ area: "composer", restore: true });
}

/** Whether the thread's right panel is open on its Board tab (a boolean, so the thread view re-renders only when it flips). */
export function useThreadBoardShown(threadId: string | null): boolean {
  const ref = rightPanelThreadRef(threadId);
  return useRightPanelStore((s) => {
    const state = selectThreadRightPanelState(s.byThreadKey, ref);
    return state.isOpen && state.activeSurfaceId === "board";
  });
}

/** The launcher's surfaces plus Board when the host serves boards and the thread is on this machine. */
export function withBoardSurface(
  offered: ReadonlySet<RightPanelLauncherSurface>,
  boardEnabled: boolean,
): ReadonlySet<RightPanelLauncherSurface> {
  return boardEnabled ? new Set([...offered, "board"]) : offered;
}
