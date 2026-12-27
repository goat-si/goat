// An agent's tab runs unthrottled so a step never meets a stalled page, and Electron then keeps drawing its guest at the
// full rate even parked off screen. The tab hibernates only once its thread is idle on this machine (the renderer's warm
// set), so beside a long run, or for a thread of another machine, the page would draw for as long as the tab lives. The
// agent's absence is enough to let Chromium throttle it: a throttled guest that is on screen still draws normally, a
// hidden one draws nothing. Whatever the agent does with the tab next, a read included, lifts the throttle first.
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
  /** Full speed now, and the idle time starts again unless a step is running. */
  const touch = (tabId: string): void => {
    if (resting.delete(tabId)) throttle(tabId, false);
    if (active.has(tabId)) disarm(tabId);
    else arm(tabId);
  };
  return {
    /** The agent's step or live control on the tab began or ended. */
    activity(tabId: string, on: boolean): void {
      if (on) active.add(tabId);
      else active.delete(tabId);
      touch(tabId);
    },
    /** The agent read the tab, or a paired person acts on it: neither is a step. */
    touch,
    /**
     * The tab's page is ready. A new guest starts unthrottled. The guest it already had only loaded a page: a page that
     * reloads itself is not use, and the agent's own navigation is a step. That load lifted the throttle, so it goes back.
     */
    guestRegistered(tabId: string, webContentsId: number): void {
      if (guests.get(tabId) === webContentsId) {
        if (resting.has(tabId)) throttle(tabId, true);
        return;
      }
      guests.set(tabId, webContentsId);
      resting.delete(tabId);
      touch(tabId);
    },
    /** Throttled now: a capture that ends leaves the guest throttled. */
    resting: (tabId: string): boolean => resting.has(tabId),
    /** The tab closed. */
    forget(tabId: string): void {
      disarm(tabId);
      active.delete(tabId);
      resting.delete(tabId);
      guests.delete(tabId);
    },
  };
}
