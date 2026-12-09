import { create } from "zustand";
import { commandFailureMessage } from "./surfaceStopControls.ts";

/**
 * Desktop threads a person took over from a preview card (SOFT_PAUSE): the person holds the thread's app
 * through live view control, the agent's input there is refused with nothing sent, and the run stays
 * alive until Hand back. An emergency stop (HARD_STOP) is a different path (stopComputerUse).
 */
export const useDesktopHolds = create<{ readonly held: Readonly<Record<string, true>> }>(() => ({ held: {} }));

function setHeld(threadId: string, held: boolean): void {
  useDesktopHolds.setState((state) => {
    if (Boolean(state.held[threadId]) === held) return state;
    const next = { ...state.held };
    if (held) next[threadId] = true;
    else delete next[threadId];
    return { held: next };
  });
}

export interface DesktopHoldClient {
  readonly liveViewTakeControl?: (input: { readonly threadId: string; readonly surface: "desktop" }) => unknown;
  readonly liveViewReleaseControl?: (input: { readonly threadId: string; readonly surface: "desktop" }) => unknown;
}

const failed = (res: unknown): boolean => Boolean(res && typeof res === "object" && "ok" in res && res.ok === false);

/** Takes the thread's desktop app over for the person. False when this client cannot hold it (the caller decides). */
export function holdDesktopThread(threadId: string, client: DesktopHoldClient | null | undefined, onError: (error: unknown) => void): boolean {
  if (!client || typeof client.liveViewTakeControl !== "function") return false;
  void Promise.resolve(client.liveViewTakeControl({ threadId, surface: "desktop" })).then((res) => {
    if (failed(res)) onError(commandFailureMessage(res, "Failed to take over the desktop app."));
    else setHeld(threadId, true);
  }, onError);
  return true;
}

/** Hand back: the agent may act on the app again (after its next observation). */
export function releaseDesktopThread(threadId: string, client: DesktopHoldClient | null | undefined, onError: (error: unknown) => void): void {
  setHeld(threadId, false);
  if (!client || typeof client.liveViewReleaseControl !== "function") return;
  void Promise.resolve(client.liveViewReleaseControl({ threadId, surface: "desktop" })).then((res) => {
    if (failed(res)) onError(commandFailureMessage(res, "Failed to hand the desktop app back."));
  }, onError);
}
