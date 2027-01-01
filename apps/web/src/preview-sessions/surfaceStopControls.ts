import { deriveThread, type HostState } from "../host/store.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { handBackRequest } from "../browser/handoffCompletion.ts";
import {
  clearDesktopExplicitHumanTakeover,
  noteExplicitBrowserTakeover,
  setDesktopExplicitHumanTakeover,
} from "../browser/personHold.ts";
import {
  deviceAndroidResume,
  devicePause,
  devicePhysicalPause,
  devicePhysicalResume,
  deviceResume,
} from "../state/device.ts";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";
import { displayBrowserTarget } from "./useComputerUseSessions.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import "../i18n/groups/drawerView.ts";
import { webT } from "../i18n/index.ts";

const CARD_TAKEOVER_PREFIX = "card:";

export type SurfaceHandoffCommand =
  | { readonly type: "handoff_take_over"; readonly threadId: string; readonly requestId: string }
  | {
      readonly type: "resolve_request";
      readonly threadId: string;
      readonly requestId: string;
      readonly outcome: "accept";
    }
  /** Computer use of another machine (a remote thread's card): its host stops it, never this one. */
  | { readonly type: "stop_computer_use"; readonly reason?: string; readonly machine: MachineRef };

export interface SurfaceControlClient {
  readonly getSnapshot?: () => { readonly state: Pick<HostState, "threads"> };
  readonly command?: (payload: SurfaceHandoffCommand) => unknown;
  readonly stopComputerUse?: (reason: string) => unknown;
  readonly resumeComputerUse?: () => unknown;
}

export function commandFailureMessage(res: unknown, fallback: string): string {
  if (!res || typeof res !== "object") return fallback;
  const record = res as {
    readonly error?: { readonly message?: string; readonly reason?: string; readonly code?: string };
    readonly message?: string;
    readonly code?: string;
  };
  return record.error?.message ?? record.error?.reason ?? record.error?.code ?? record.message ?? record.code ?? fallback;
}

export function runtimeTabIdForCard(card: Pick<PreviewCard, "tabId" | "runtimeTabId" | "threadId">): string | null {
  if (card.runtimeTabId) return card.runtimeTabId;
  if (!card.tabId) return null;
  if (card.tabId.startsWith("[")) return card.tabId;
  if (!card.threadId) return null;
  // The desktop app names a popup after the whole id of its opener: [..., "tab-1"]:popup:1.
  const [, openerTabId, popupSuffix] = /^(.+?)(:popup:\d+)?$/.exec(card.tabId) ?? [];
  return JSON.stringify([GOAT2_ENVIRONMENT_ID, card.threadId, null, openerTabId]) + (popupSuffix ?? "");
}

export function isBrowserCardTakenOver(
  card: Pick<PreviewCard, "id" | "kind" | "tabId" | "runtimeTabId" | "threadId" | "target" | "status">,
  explicitTakeovers: Readonly<Record<string, string>>,
): boolean {
  if (card.kind !== "browser") return false;
  // An ended card without its own tab would match the other tabs of its thread.
  if (card.status === "stopped" && runtimeTabIdForCard(card) === null) return false;
  const realTabIds = resolveBrowserRuntimeTabIds(card);
  if (realTabIds.length > 0) {
    return realTabIds.some((id) => Boolean(explicitTakeovers[id]));
  }
  return Boolean(explicitTakeovers[`${CARD_TAKEOVER_PREFIX}${card.id}`]);
}

export function resolveBrowserRuntimeTabIds(
  card: Pick<PreviewCard, "kind" | "tabId" | "threadId" | "target">,
): readonly string[] {
  if (card.kind !== "browser") return [];
  const direct = runtimeTabIdForCard(card);
  if (direct) return [direct];
  if (!card.threadId) return [];
  const threadSessions = Object.values(useAgentBrowserSessions.getState().sessions).filter(
    (session) => session.environmentId === GOAT2_ENVIRONMENT_ID && session.threadId === card.threadId,
  );
  if (!threadSessions.length) return [];
  const targetMatches = threadSessions.filter((session) => displayBrowserTarget(session.url) === card.target);
  const selected = targetMatches.length > 0 ? targetMatches : threadSessions;
  return [...new Set(selected.map((session) => session.runtimeTabId))];
}

/** Stops desktop computer use on this host, or on `machine` for a card of a thread on another machine. */
export function stopDesktopComputerUse(
  client: SurfaceControlClient | null | undefined,
  reason: string,
  onError: (error: unknown) => void,
  machine?: MachineRef,
): void {
  if (machine) {
    if (!client || typeof client.command !== "function") return;
    const trimmed = reason.trim();
    const frame: SurfaceHandoffCommand = { type: "stop_computer_use", ...(trimmed ? { reason: trimmed } : {}), machine };
    void Promise.resolve(client.command(frame)).then(
      (res) => {
        if (res && typeof res === "object" && "ok" in res && res.ok === false) {
          onError(commandFailureMessage(res, webT("drawerView.stopComputerUseFailed")));
        }
      },
      onError,
    );
    return;
  }
  if (!client || typeof client.stopComputerUse !== "function") return;
  void Promise.resolve(client.stopComputerUse(reason)).then(
    (res) => {
      if (res && typeof res === "object" && "ok" in res && res.ok === false) {
        onError(commandFailureMessage(res, webT("drawerView.stopComputerUseFailed")));
      }
    },
    onError,
  );
}

/** Stop browser control without ending the chat turn or opening the right panel. */
export function stopBrowserCard(
  card: Pick<PreviewCard, "id" | "kind" | "tabId" | "threadId" | "target">,
  client: SurfaceControlClient | null | undefined,
  onError: (error: unknown) => void,
): void {
  const threadId = card.threadId ?? "";
  const realTabIds = resolveBrowserRuntimeTabIds(card);
  for (const runtimeTabId of realTabIds) {
    noteExplicitBrowserTakeover(threadId, runtimeTabId, true);
    void setDesktopExplicitHumanTakeover(runtimeTabId, true, onError);
  }
  if (realTabIds.length === 0) {
    noteExplicitBrowserTakeover(threadId, `${CARD_TAKEOVER_PREFIX}${card.id}`, true);
  }
  if (client && card.threadId && typeof client.getSnapshot === "function" && typeof client.command === "function") {
    const threadView = client.getSnapshot().state.threads[card.threadId];
    const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
    if (openHandoff) {
      void Promise.resolve(
        client.command({ type: "handoff_take_over", threadId: card.threadId, requestId: openHandoff.requestId }),
      ).then(
        (res) => {
          if (res && typeof res === "object" && "ok" in res && res.ok === false) {
            onError(commandFailureMessage(res, webT("drawerView.takeOverBrowserFailed")));
          }
        },
        onError,
      );
    }
  }
}

export function resumeBrowserCard(
  card: Pick<PreviewCard, "id" | "kind" | "tabId" | "threadId" | "target">,
  client: SurfaceControlClient | null | undefined,
  onError: (error: unknown) => void,
): void {
  const threadId = card.threadId ?? "";
  const realTabIds = resolveBrowserRuntimeTabIds(card);
  for (const runtimeTabId of realTabIds) {
    noteExplicitBrowserTakeover(threadId, runtimeTabId, false);
    void clearDesktopExplicitHumanTakeover(runtimeTabId, onError);
  }
  if (realTabIds.length === 0) {
    noteExplicitBrowserTakeover(threadId, `${CARD_TAKEOVER_PREFIX}${card.id}`, false);
  }
  if (client && card.threadId && typeof client.getSnapshot === "function" && typeof client.command === "function") {
    const openHandoff = handBackRequest(client.getSnapshot().state.threads[card.threadId]);
    if (openHandoff) {
      void Promise.resolve(
        client.command({
          type: "resolve_request",
          threadId: card.threadId,
          requestId: openHandoff.requestId,
          outcome: "accept",
        }),
      ).then(
        (res) => {
          if (res && typeof res === "object" && "ok" in res && res.ok === false) {
            onError(commandFailureMessage(res, webT("drawerView.handBackBrowserFailed")));
          }
        },
        onError,
      );
    }
  }
}

export interface DeviceStopTarget {
  readonly deviceId?: string | undefined;
  readonly hostId?: string | undefined;
  readonly platform?: "ios" | "android" | undefined;
  readonly physical?: boolean | undefined;
}

/** A physical iPhone attached to this machine: the physical-iOS service pauses it. One on another device host goes
 * through the device hub's own pause with its host, like every other device there. */
const isLocalPhysicalIos = (target: DeviceStopTarget) =>
  target.platform === "ios" && target.physical === true && (target.hostId === undefined || target.hostId === "local");

/** Pausing a device leaves the chat turn and session card open. */
export function stopDeviceTarget(
  target: DeviceStopTarget,
  deps?: {
    readonly pausePhysicalIos?: typeof devicePhysicalPause;
    readonly pauseDevice?: typeof devicePause;
  },
): Promise<unknown> | undefined {
  if (!target.deviceId) return undefined;
  if (isLocalPhysicalIos(target)) {
    return (deps?.pausePhysicalIos ?? devicePhysicalPause)(
      { udid: target.deviceId },
      GOAT2_ENVIRONMENT_ID,
    );
  }
  return (deps?.pauseDevice ?? devicePause)(
    {
      deviceId: target.deviceId,
      ...(target.hostId ? { hostId: target.hostId } : {}),
    },
    GOAT2_ENVIRONMENT_ID,
  );
}

export function resumeDeviceTarget(
  target: DeviceStopTarget,
  deps: {
    readonly resumePhysicalIos: typeof devicePhysicalResume;
    readonly refresh: () => void;
    readonly resumePhysicalAndroid?: typeof deviceAndroidResume;
    readonly resumeDevice?: typeof deviceResume;
  },
): Promise<unknown> | undefined {
  if (!target.deviceId) return undefined;
  if (isLocalPhysicalIos(target)) {
    return deps.resumePhysicalIos({ udid: target.deviceId }, GOAT2_ENVIRONMENT_ID);
  }
  if (target.platform === "android" && target.physical) {
    if (deps.resumePhysicalAndroid) {
      return deps.resumePhysicalAndroid(
        { serial: target.deviceId, ...(target.hostId ? { hostId: target.hostId } : {}) },
        GOAT2_ENVIRONMENT_ID,
      );
    }
    deps.refresh();
    return undefined;
  }
  if (deps.resumeDevice) {
    return deps.resumeDevice(
      { deviceId: target.deviceId, ...(target.hostId ? { hostId: target.hostId } : {}) },
      GOAT2_ENVIRONMENT_ID,
    );
  }
  deps.refresh();
  return undefined;
}
