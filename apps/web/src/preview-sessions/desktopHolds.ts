import { create } from "zustand";
import type { MachineRef } from "@goat2/contracts-rs";
import { commandFailureMessage } from "./surfaceStopControls.ts";
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

/**
 * Desktop threads a person took over from a preview card (SOFT_PAUSE): the person holds the thread's app
 * through live view control, the agent's input there is refused with nothing sent, and the run stays
 * alive until Hand back. An emergency stop (HARD_STOP) is a different path (stopComputerUse).
 *
 * The flag follows the host: it is set only after the host granted the hold, and it clears as soon as the
 * host reports the control ended (an emergency stop, a lost driver, a closed live view) or the host
 * connection drops, so a card never says "you're in control" while the agent may act again.
 */
export const useDesktopHolds = create<{ readonly held: Readonly<Record<string, true>> }>(() => ({ held: {} }));

interface ControlState {
  readonly threadId: string;
  readonly surface: string;
  readonly controller: string;
}

export interface DesktopHoldClient {
  readonly liveViewTakeControl?: (input: { readonly threadId: string; readonly surface: "desktop"; readonly machine?: MachineRef }) => unknown;
  readonly liveViewReleaseControl?: (input: { readonly threadId: string; readonly surface: "desktop"; readonly machine?: MachineRef }) => unknown;
  readonly subscribeLiveViewControl?: (cb: (control: ControlState) => void) => () => void;
  readonly subscribe?: (listener: () => void) => () => void;
  readonly getSnapshot?: () => { readonly connection?: string };
}

const watchers = new Map<string, () => void>();

function clearHold(threadId: string): void {
  watchers.get(threadId)?.();
  watchers.delete(threadId);
  useDesktopHolds.setState((state) => {
    if (!state.held[threadId]) return state;
    const next = { ...state.held };
    delete next[threadId];
    return { held: next };
  });
}

function setHolding(threadId: string, client: DesktopHoldClient): void {
  if (!watchers.has(threadId)) {
    const offControl =
      typeof client.subscribeLiveViewControl === "function"
        ? client.subscribeLiveViewControl((control) => {
            if (control.threadId === threadId && control.surface === "desktop" && control.controller !== "you") clearHold(threadId);
          })
        : undefined;
    const offConnection =
      typeof client.subscribe === "function"
        ? client.subscribe(() => {
            if (client.getSnapshot?.().connection !== "open") clearHold(threadId);
          })
        : undefined;
    watchers.set(threadId, () => {
      offControl?.();
      offConnection?.();
    });
  }
  useDesktopHolds.setState((state) => (state.held[threadId] ? state : { held: { ...state.held, [threadId]: true } }));
}

const failed = (res: unknown): boolean => Boolean(res && typeof res === "object" && "ok" in res && res.ok === false);

/**
 * Takes the thread's desktop app over for the person. False when this client cannot hold it (the caller decides).
 * `onSettled` hears whether the host granted the hold, once its answer arrives. `machine` names the machine of a thread
 * that runs on another one, so the hold goes to the machine whose desktop the agent drives.
 */
export function holdDesktopThread(
  threadId: string,
  client: DesktopHoldClient | null | undefined,
  onError: (error: unknown) => void,
  onSettled?: (granted: boolean) => void,
  machine?: MachineRef,
): boolean {
  if (!client || typeof client.liveViewTakeControl !== "function") return false;
  const holder = client;
  void Promise.resolve(holder.liveViewTakeControl?.({ threadId, surface: "desktop", ...(machine ? { machine } : {}) })).then((res) => {
    if (failed(res)) {
      onError(commandFailureMessage(res, webT("surfaceView.takeOverAppFailed")));
      onSettled?.(false);
    } else {
      setHolding(threadId, holder);
      onSettled?.(true);
    }
  }, (error: unknown) => {
    onError(error);
    onSettled?.(false);
  });
  return true;
}

/** Hand back: the agent may act on the app again (after its next observation). */
export function releaseDesktopThread(
  threadId: string,
  client: DesktopHoldClient | null | undefined,
  onError: (error: unknown) => void,
  machine?: MachineRef,
): void {
  clearHold(threadId);
  if (!client || typeof client.liveViewReleaseControl !== "function") return;
  void Promise.resolve(client.liveViewReleaseControl({ threadId, surface: "desktop", ...(machine ? { machine } : {}) })).then((res) => {
    if (failed(res)) onError(commandFailureMessage(res, webT("surfaceView.handBackAppFailed")));
  }, onError);
}
