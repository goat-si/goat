// Unthrottled guests keep painting offscreen even during long or remote runs. Wake idle tabs for reads too.
import { backgroundThrottlingHoldReasons } from "../window/backgroundThrottling.ts";
import { AGENT_TAB_IDLE_MS } from "./automation/AutomationAgentTabSleep.ts";
import type { DesktopPreviewTabState } from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";

export interface AgentTabIdleThrottleDeps {
  readonly port: Pick<PreviewPort, "setTimeout" | "clearTimeout" | "fromId">;
  readonly store: { get(): ReadonlyMap<string, Pick<DesktopPreviewTabState, "webContentsId" | "capturing">> };
  /** Agent input on its way to the page, or a dialog open on it. */
  readonly busy: (tabId: string) => boolean;
}

/** For a manager whose pages all stay awake, whatever happens in them. */
export const alwaysOr = (always: boolean | undefined, isAwake: (tabId: string) => boolean): ((tabId: string) => boolean) => always === true ? () => true : isAwake;

export function createAgentTabIdleThrottle(deps: AgentTabIdleThrottleDeps) {
  const guestOf = (tabId: string): Electron.WebContents | null => {
    const id = deps.store.get().get(tabId)?.webContentsId;
    const guest = id == null ? null : (deps.port.fromId(id) ?? null);
    return guest?.isDestroyed() === false ? guest : null;
  };
  const timers = new Map<string, unknown>();
  const guests = new Map<string, number>();
  const resting = new Set<string>();
  const active = new Set<string>();
  const throttle = (tabId: string, on: boolean): void => {
    try { guestOf(tabId)?.setBackgroundThrottling(on); } catch { /* destroyed guest */ }
  };
  const disarm = (tabId: string): void => {
    if (timers.has(tabId)) deps.port.clearTimeout(timers.get(tabId));
    timers.delete(tabId);
  };
  const arm = (tabId: string): void => {
    disarm(tabId);
    timers.set(tabId, deps.port.setTimeout(() => {
      timers.delete(tabId);
      const guest = guestOf(tabId);
      if (guest === null) return;
      if (deps.busy(tabId) || deps.store.get().get(tabId)?.capturing || backgroundThrottlingHoldReasons(guest).length > 0) return arm(tabId);
      resting.add(tabId);
      throttle(tabId, true);
    }, AGENT_TAB_IDLE_MS));
  };
  const touch = (tabId: string): void => {
    if (resting.delete(tabId)) throttle(tabId, false);
    if (active.has(tabId)) disarm(tabId);
    else arm(tabId);
  };
  return {
    activity(tabId: string, on: boolean): void {
      if (on) active.add(tabId);
      else active.delete(tabId);
      touch(tabId);
    },
    /** The agent read the tab, or a paired person acts on it: neither is a step. */
    touch,
    // A page can reload itself and lift the throttle without any agent activity.
    guestRegistered(tabId: string, webContentsId: number): void {
      if (guests.get(tabId) === webContentsId) {
        if (resting.has(tabId)) throttle(tabId, true);
        return;
      }
      guests.set(tabId, webContentsId);
      resting.delete(tabId);
      touch(tabId);
    },
    resting: (tabId: string): boolean => resting.has(tabId),
    forget(tabId: string): void {
      disarm(tabId);
      active.delete(tabId);
      resting.delete(tabId);
      guests.delete(tabId);
    },
  };
}
