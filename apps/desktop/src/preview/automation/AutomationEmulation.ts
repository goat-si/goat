// Share the guest's emulated media with preview theme updates until reset restores the preview theme.
import { emulationPlan, type CdpStep, type PreviewColorScheme, type TabEmulationState } from "../../screen/ScreenTabEmulate.ts";
import { setAgentMedia } from "../EmulatedMedia.ts";
import type { AutomationController } from "./AutomationPort.ts";
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPortsContract.ts";
import type { NetworkRecorder } from "./AutomationNetworkRecorder.ts";

export { mediaFeaturesFor, setAgentMedia } from "../EmulatedMedia.ts";

/** Longest wait for one Emulation/Network command (a renderer paused on a dialog never answers them). */
export const EMULATION_STEP_TIMEOUT_MS = 2_000;
export const EMULATION_RESET_DIALOG_WAIT_MS = 60_000;

export type EmulationRun = "ok" | "dialog_open" | "failed";

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | "timeout"> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    promise,
    new Promise<"timeout">((resolve) => {
      timer = setTimeout(() => resolve("timeout"), ms);
    }),
  ]).finally(() => clearTimeout(timer));
}

export interface ZoomControlHandle {
  getZoomFactor(): number;
  setZoomFactor(factor: number): void;
}

function normalizeZoomForResize(zoom: ZoomControlHandle): (() => void) | null {
  try {
    const previous = zoom.getZoomFactor();
    if (previous === 1) return null;
    zoom.setZoomFactor(1);
    return () => {
      try {
        zoom.setZoomFactor(previous);
      } catch {
        // Guest already destroyed.
      }
    };
  } catch {
    return null;
  }
}

export async function runEmulationPlan(
  session: Pick<AutomationCdpSession, "send">,
  steps: ReadonlyArray<CdpStep>,
  dialogOpen: () => boolean,
  timeoutMs: number = EMULATION_STEP_TIMEOUT_MS,
  zoom?: ZoomControlHandle,
  keepZoom?: (restore: () => void) => void,
): Promise<EmulationRun> {
  const hasViewportResize = steps.some((step) => step.method === "Emulation.setDeviceMetricsOverride");
  if (hasViewportResize && zoom) {
    const restore = normalizeZoomForResize(zoom);
    if (restore) keepZoom?.(restore);
  }
  for (const step of steps) {
    if (dialogOpen()) return "dialog_open";
    const answered = await withTimeout(
      session.send(step.method, step.params).then(
        () => "ok" as const,
        () => "failed" as const,
      ),
      timeoutMs,
    );
    if (answered !== "ok") return "failed";
  }
  return "ok";
}

// Clear media first so theme updates take effect while the renderer waits for a dialog.
// Chromium never reports window.prompt() closing, so listen for the browser's signal too.
export async function clearTabEmulation(input: {
  readonly session: Pick<AutomationCdpSession, "send" | "onEvent">;
  readonly previous: TabEmulationState;
  readonly preview: PreviewColorScheme;
  readonly webContentsId: number | null;
  readonly dialogOpen: () => boolean;
  readonly dialogClosed?: () => { readonly promise: Promise<void>; readonly cancel: () => void };
  readonly dialogWaitMs?: number;
}): Promise<EmulationRun> {
  setAgentMedia(input.webContentsId, null);
  const steps = emulationPlan(input.previous, null, input.preview);
  if (steps.length === 0) return "ok";
  if (input.dialogOpen()) {
    const settled = input.dialogClosed?.();
    const closed = await new Promise<boolean>((resolve) => {
      const finish = (value: boolean) => {
        clearTimeout(timer);
        off();
        settled?.cancel();
        resolve(value);
      };
      const timer = setTimeout(() => finish(false), input.dialogWaitMs ?? EMULATION_RESET_DIALOG_WAIT_MS);
      const off = input.session.onEvent((method) => {
        if (method === "Page.javascriptDialogClosed") finish(true);
      });
      void settled?.promise.then(() => finish(true));
    });
    if (!closed) return "dialog_open";
  }
  return runEmulationPlan(input.session, steps, input.dialogOpen);
}

export interface AgentEmulationFields {
  network?: NetworkRecorder | undefined;
  /** What tab.emulate set on this guest; cleared at the cell end (host) or when a person takes the tab. */
  emulation?: TabEmulationState | null;
  /** The emulation must be cleared; retried on every state event until the clear lands. */
  emulationMustClear?: boolean;
  /** The clear under way and the plan being sent: never both, or the later answer would undo the other's work. */
  emulationClearing?: Promise<boolean> | undefined;
  emulationApplying?: Promise<unknown> | undefined;
  restoreZoom?: (() => void) | undefined;
}

interface EmulatedTab extends AgentEmulationFields {
  readonly webContentsId: number | null;
  readonly closed: boolean;
  readonly controller: AutomationController;
  readonly incidentalHumanGesture?: boolean;
}

// A takeover ends the lease, so use the guest's session for cleanup.
// Retry on state changes until cleanup succeeds.
export function createAgentEmulationKeeper(deps: {
  readonly tabs: Pick<AutomationTabSource, "cdp" | "state" | "hasOpenDialog" | "waitForDialogClosed">;
  readonly tabOf: (runtimeTabId: string) => EmulatedTab | undefined;
}) {
  const drop = (tab: EmulatedTab): void => {
    setAgentMedia(tab.webContentsId, null);
    tab.emulation = null;
    tab.emulationMustClear = false;
    tab.emulationClearing = undefined;
    tab.emulationApplying = undefined;
    tab.restoreZoom = undefined;
  };
  const clearNow = async (runtimeTabId: string, tab: EmulatedTab): Promise<boolean> => {
    while (tab.emulationApplying) await tab.emulationApplying;
    const previous = tab.emulation;
    if (!previous) {
      tab.emulationMustClear = false;
      return true;
    }
    try {
      const session = await deps.tabs.cdp(runtimeTabId);
      if (session === null || typeof session === "string") return false;
      const preview = deps.tabs.state(runtimeTabId)?.colorScheme ?? "system";
      const waitForClosed = deps.tabs.waitForDialogClosed;
      const ran = await clearTabEmulation({
        session, previous, preview, webContentsId: tab.webContentsId, dialogOpen: () => deps.tabs.hasOpenDialog?.(runtimeTabId) === true,
        ...(waitForClosed ? { dialogClosed: () => waitForClosed(runtimeTabId) } : {}),
      });
      if (ran !== "ok") return false;
      if (tab.emulation === previous) {
        tab.restoreZoom?.();
        drop(tab);
      }
      return true;
    } catch {
      return false;
    }
  };
  const tryClear = (runtimeTabId: string, tab: EmulatedTab): Promise<boolean> => {
    if (!tab.emulation) {
      tab.emulationMustClear = false;
      return Promise.resolve(true);
    }
    if (tab.emulationClearing) return tab.emulationClearing;
    if (!tab.emulationMustClear || tab.closed) return Promise.resolve(false);
    const clearing = clearNow(runtimeTabId, tab).finally(() => {
      if (tab.emulationClearing === clearing) tab.emulationClearing = undefined;
    });
    tab.emulationClearing = clearing;
    return clearing;
  };
  return {
    drop,
    afterState(runtimeTabId: string, tab: EmulatedTab): void {
      if (tab.emulation && tab.controller === "human" && tab.incidentalHumanGesture !== true) tab.emulationMustClear = true;
      if (tab.emulationMustClear) void tryClear(runtimeTabId, tab);
    },
    requestClear(runtimeTabId: string): Promise<boolean> {
      const tab = deps.tabOf(runtimeTabId);
      if (!tab?.emulation) return Promise.resolve(true);
      tab.emulationMustClear = true;
      return tryClear(runtimeTabId, tab);
    },
  };
}
