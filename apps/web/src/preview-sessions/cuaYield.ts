// The stage's cua.yield (Part 15 P15-4): the person's first click or key on a live surface in Stage Mode pauses the
// agent there, and Resume hands it back. No new host method: the host already refuses agent input while a person holds
// a live-view lease (crates/goat2-host-cua/src/cua/live_control.rs Rule 3 for app windows, goat2-host-screen
// live_control.rs for browser tabs), and a paused device takes no agent input. Every dispatch writes its host command
// synchronously in the caller's event handler; the promise only says whether the host granted it.
import type { MachineRef } from "@goat2/contracts-rs";
import { holdDesktopThread, type DesktopHoldClient } from "./desktopHolds.ts";
import { commandFailureMessage, stopDeviceTarget } from "./surfaceStopControls.ts";
import { browserLiveTabId } from "./browserLiveTabId.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import "../i18n/groups/drawerView.ts";
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

type LiveTarget = {
  readonly threadId: string;
  readonly surface: "desktop" | "browser";
  readonly tabId?: string;
  readonly machine?: MachineRef;
};

export type CuaYieldClient = Omit<DesktopHoldClient, "liveViewTakeControl" | "liveViewReleaseControl"> & {
  readonly liveViewTakeControl?: (input: LiveTarget) => unknown;
  readonly liveViewReleaseControl?: (input: LiveTarget) => unknown;
};

export interface CuaYieldDeps {
  readonly pauseDevice?: typeof stopDeviceTarget;
}

const failed = (res: unknown): boolean => Boolean(res && typeof res === "object" && "ok" in res && res.ok === false);

function granted(pending: unknown, onError: (error: unknown) => void, fallback: string): Promise<boolean> {
  return Promise.resolve(pending).then(
    (res) => {
      if (!failed(res)) return true;
      onError(commandFailureMessage(res, fallback));
      return false;
    },
    (error: unknown) => {
      onError(error);
      return false;
    },
  );
}

function browserTarget(card: PreviewCard, threadId: string): LiveTarget {
  const tabId = browserLiveTabId(card);
  return {
    threadId,
    surface: "browser",
    ...(tabId ? { tabId } : {}),
    ...(card.machine ? { machine: card.machine } : {}),
  };
}

/**
 * Pauses the agent on `card` for the person. An app window: the person takes the live-view lease on the card's machine
 * (the card's Take over, SOFT_PAUSE); an open handoff request stays where the person answers it. A browser tab: the
 * live-view lease for the tab. A device: the device pauses on its own device host. Nothing is marked held here: the
 * stage reads holding from what the host reports (desktop holds, live-view control, the device's paused flag), so a
 * refused or revoked yield never reads as the person's control. Resolves true once the host granted it, false when it
 * refused or this client cannot yield the surface.
 */
export function cuaYield(
  card: PreviewCard,
  client: CuaYieldClient | null | undefined,
  onError: (error: unknown) => void,
  deps: CuaYieldDeps = {},
): Promise<boolean> {
  if (card.kind === "device") {
    try {
      const pending = (deps.pauseDevice ?? stopDeviceTarget)({
        deviceId: card.deviceId,
        hostId: card.deviceHostId,
        platform: card.devicePlatform,
        physical: card.devicePhysical,
      });
      if (pending) return granted(pending, onError, webT("drawerView.pauseDeviceFailed"));
      onError(webT("surfaceView.noLiveControl"));
      return Promise.resolve(false);
    } catch (error) {
      onError(error);
      return Promise.resolve(false);
    }
  }
  const threadId = card.threadId;
  if (!client || !threadId) {
    onError(webT("surfaceView.noLiveControl"));
    return Promise.resolve(false);
  }
  if (card.kind === "browser") {
    if (typeof client.liveViewTakeControl !== "function") {
      onError(webT("surfaceView.noLiveControl"));
      return Promise.resolve(false);
    }
    return granted(client.liveViewTakeControl(browserTarget(card, threadId)), onError, webT("surfaceView.takeOverTabFailed"));
  }
  if (card.kind !== "desktop") return Promise.resolve(false);
  return new Promise<boolean>((resolve) => {
    if (holdDesktopThread(threadId, client, onError, resolve, card.machine)) return;
    onError(webT("surfaceView.noLiveControl"));
    resolve(false);
  });
}

/**
 * What the card's own Resume does not release: the browser tab's live-view lease the stage took. The caller runs the
 * card's Resume after it (previewCardControls.ts), which hands back holds, explicit takeovers and paused devices.
 */
export function cuaReleaseBrowserLease(
  card: PreviewCard,
  client: CuaYieldClient | null | undefined,
  onError: (error: unknown) => void,
): void {
  if (card.kind !== "browser" || !card.threadId || !client || typeof client.liveViewReleaseControl !== "function") return;
  void granted(client.liveViewReleaseControl(browserTarget(card, card.threadId)), onError, webT("surfaceView.handBackTabFailed"));
}
