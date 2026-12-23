// An agent's tab runs unthrottled so a step never meets a stalled page, and Electron then keeps drawing its guest at the
// full rate even parked off screen. The tab hibernates only once its thread is idle on this machine (the renderer's warm
// set), so beside a long run, or for a thread of another machine, the page would draw for as long as the tab lives. The
// agent's absence is enough to let Chromium throttle it: a throttled guest that is on screen still draws normally, a
// hidden one draws nothing, and the agent's next step lifts the throttle before it runs.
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

export function createAgentTabIdleThrottle(deps: AgentTabIdleThrottleDeps) {
  const guestOf = (tabId: string): Electron.WebContents | null => {
    const id = deps.store.get().get(tabId)?.webContentsId;
    const guest = id == null ? null : (deps.port.fromId(id) ?? null);
    return guest?.isDestroyed() === false ? guest : null;
  };
  const timers = new Map<string, unknown>();
  const resting = new Set<string>();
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
  return {
    /** The agent's step or live control on the tab began or ended. */
    activity(tabId: string, active: boolean): void {
      if (!active) return arm(tabId);
      disarm(tabId);
      if (resting.delete(tabId)) throttle(tabId, false);
    },
    /** Throttled now: a capture that ends leaves the guest throttled. */
    resting: (tabId: string): boolean => resting.has(tabId),
    /** The tab closed, or its guest went away. */
    forget(tabId: string): void {
      disarm(tabId);
      resting.delete(tabId);
    },
  };
}
