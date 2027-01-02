// Adapted from GOAT 1 AgentScreenCardsToggle.tsx @916b5ccc1b2; GOAT 2 session adapter.
import type { MachineRef } from "@goat2/contracts-rs";
import "../i18n/groups/stage.ts";
import { ListIcon, PresentationIcon, SquareIcon } from "../components/solar/index.tsx";
import { toastManager } from "../components/ui/toast";
import { useWebT, webT } from "../i18n/index.ts";
import { useFinalScreenshot } from "./finalScreenshotStore.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { isSessionDeviceGone } from "./deviceSessionPresence.ts";
import { isPreviewStackShown, usePreviewSessionStack } from "./previewSessionStackStore.ts";
import {
  devicePause,
  devicePhysicalPause,
  readDevicePhysicalMeta,
  useDeviceState,
} from "../state/device.ts";
import { useExplicitTakeoverTabs } from "../browser/personHold.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  commandFailureMessage,
  isBrowserCardTakenOver,
  stopBrowserCard,
  stopDesktopComputerUse,
  stopDeviceTarget,
} from "./surfaceStopControls.ts";
import { heldPopupCards } from "./heldPopupCards.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { preloadStageMode } from "./stageModeSurfaces.ts";
import { preloadPreviewSessionStack } from "./deferredPreviewSessionStack.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import "../i18n/groups/drawerView.ts";
import { deviceErrorText } from "../device/deviceErrorText.ts";

// One ref function per thread, so the stage button's availability flag is set once per mount (a new ref function each
// render would clear and set it again on every commit). Counted, so a thread shown in two panes stays available until
// its last button goes.
const stageAvailabilityRefs = new Map<string, (node: HTMLButtonElement | null) => (() => void) | undefined>();
const stageAvailabilityMounts = new Map<string, number>();
function stageAvailabilityRef(threadId: string): (node: HTMLButtonElement | null) => (() => void) | undefined {
  let ref = stageAvailabilityRefs.get(threadId);
  if (!ref) {
    ref = (node) => {
      if (!node) return undefined;
      stageAvailabilityMounts.set(threadId, (stageAvailabilityMounts.get(threadId) ?? 0) + 1);
      usePreviewSessionStack.getState().setStageAvailable(threadId, true);
      return () => {
        const left = (stageAvailabilityMounts.get(threadId) ?? 1) - 1;
        if (left > 0) {
          stageAvailabilityMounts.set(threadId, left);
          return;
        }
        stageAvailabilityMounts.delete(threadId);
        stageAvailabilityRefs.delete(threadId);
        usePreviewSessionStack.getState().setStageAvailable(threadId, false);
      };
    };
    stageAvailabilityRefs.set(threadId, ref);
  }
  return ref;
}

function isActiveBrowserSessionCard(
  card: PreviewCard,
  explicitTakeovers: ReturnType<typeof useExplicitTakeoverTabs>,
): boolean {
  if (card.kind !== "browser" || card.status === "idle") return false;
  if (card.status === "stopped" && !(card.keepLive === true && !!card.runId)) return false;
  return !isBrowserCardTakenOver(card, explicitTakeovers);
}

export function AgentScreenCardsToggle({ threadId }: { readonly threadId: string }) {
  const t = useWebT();
  const { cards, desktopActive, stopped, client } = useComputerUseSessions();
  const picture = useFinalScreenshot(null, threadId);
  const { state: devices } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const explicitTakeovers = useExplicitTakeoverTabs();
  const shown = usePreviewSessionStack((s) => isPreviewStackShown(s, threadId));
  const hidden = usePreviewSessionStack((s) => s.hidden[threadId] ?? EMPTY);
  const setShown = usePreviewSessionStack((s) => s.setShown);
  const stageOpen = usePreviewSessionStack((s) => s.stage[threadId] === true);
  const setStage = usePreviewSessionStack((s) => s.setStage);
  const own = cards.filter((card) => card.threadId === threadId);
  const heldPopups = heldPopupCards(explicitTakeovers, own, () => "").filter((card) => card.threadId === threadId);
  const allDeviceSessions = devices.hostStatus === "disabled" ? [] : devices.sessions;
  const deviceSessions = allDeviceSessions.filter((session) => session.threadId === threadId);
  const hasDevice = deviceSessions.length > 0;
  // This host's desktop, browser cards and devices: never from a thread of another machine, whose Stop all stops only
  // that machine's desktop (below). The global Esc still stops this host's desktop from anywhere.
  const remoteView = threadKeyParts(threadId) !== null;
  const localCards = cards.filter((card) => !card.machine);
  const hasDesktopActive =
    !remoteView &&
    !stopped &&
    ((desktopActive ?? localCards.some((card) => card.kind === "desktop" && card.status !== "stopped")) ||
      localCards.some((card) => card.kind === "desktop" && card.keepLive === true && !!card.runId));
  const remoteDesktopMachines = new Map<string, MachineRef>();
  for (const card of own) {
    if (card.kind === "desktop" && card.machine && card.status !== "stopped") remoteDesktopMachines.set(card.machine.nodeId, card.machine);
  }
  const activeBrowserCards = remoteView
    ? []
    : cards.filter((card) => isActiveBrowserSessionCard(card, explicitTakeovers));
  const activeDeviceTargets = new Map<
    string,
    { readonly hostId: string; readonly deviceId: string; readonly platform: "ios" | "android"; readonly physical?: boolean }
  >();
  for (const session of remoteView ? [] : allDeviceSessions) {
    const key = `${session.hostId}:${session.deviceId}`;
    if (activeDeviceTargets.has(key) || isSessionDeviceGone(devices, session)) continue;
    const device = devices.devices.find((item) => item.hostId === session.hostId && item.id === session.deviceId);
    if (device && readDevicePhysicalMeta(device).paused === true) continue;
    activeDeviceTargets.set(key, {
      hostId: session.hostId,
      deviceId: session.deviceId,
      platform: session.platform,
      ...(device?.physical ? { physical: true } : {}),
    });
  }
  const hasActiveBrowser = activeBrowserCards.length > 0;
  const hasActiveDevice = activeDeviceTargets.size > 0;
  const canStop = hasDesktopActive || remoteDesktopMachines.size > 0 || hasActiveBrowser || hasActiveDevice;
  const hasNonDesktop = hasActiveBrowser || hasActiveDevice;
  const stopLabel = hasNonDesktop
    ? t("previewSessions.stopAllSessions")
    : t("previewSessions.stopAll");
  const stopHint = hasNonDesktop
    ? t("previewSessions.stopAllSessionsHint")
    : t("previewSessions.stopAllHint");
  const reportStopError = (error: unknown) => {
    const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
    toastManager.add({
      type: "error",
      title: t("previewSessions.stop"),
      description: deviceErrorText(detail),
    });
  };
  const handleStopAll = () => {
    if (hasDesktopActive) {
      stopDesktopComputerUse(client, "Stopped by user", reportStopError);
    }
    for (const machine of remoteDesktopMachines.values()) {
      stopDesktopComputerUse(client, "Stopped by user", reportStopError, machine);
    }
    for (const browserCard of activeBrowserCards) {
      stopBrowserCard(browserCard, client, reportStopError);
    }
    for (const target of activeDeviceTargets.values()) {
      try {
        const pending = stopDeviceTarget(target, {
          pausePhysicalIos: devicePhysicalPause,
          pauseDevice: devicePause,
        });
        if (pending) {
          void Promise.resolve(pending).then((res) => {
            if (res && typeof res === "object" && "ok" in res && res.ok === false) {
              reportStopError(commandFailureMessage(res, webT("drawerView.pauseDeviceFailed")));
            }
          }, reportStopError);
        }
      } catch (error) {
        reportStopError(error);
      }
    }
  };
  const pressed = shown && ![...own, ...heldPopups].some((card) => hidden.includes(card.id)) && !deviceSessions.some((session) =>
    hidden.includes(JSON.stringify([session.threadId, "device", session.hostId, session.deviceId])),
  );
  const hasCards = own.length > 0 || heldPopups.length > 0 || hasDevice || picture !== null;
  if (!hasCards && !canStop) return null;
  // Stage Mode (P15-4) is offered while this thread has a live surface; the button's lifetime is that availability,
  // which the command palette reads for its Enter / Exit stage mode entry (a React 19 ref with cleanup, no effect).
  const trackStageAvailable = stageAvailabilityRef(threadId);
  return <span className="flex shrink-0 items-center gap-1" data-agent-screen-controls="">
    {canStop && <HintTooltip label={stopHint} describe><button type="button" data-agent-screen-stop-all="" className="flex size-7 items-center justify-center rounded-lg text-destructive hover:bg-accent" aria-label={stopLabel} onClick={handleStopAll}><SquareIcon className="size-3.5 fill-current" /></button></HintTooltip>}
    {hasCards && <HintTooltip label={t(pressed ? "previewSessions.hide" : "previewSessions.show")}><button type="button" data-agent-screen-toggle="" className="flex size-7 items-center justify-center rounded-lg hover:bg-accent" aria-label={t("previewSessions.title")} aria-pressed={pressed} onPointerEnter={preloadPreviewSessionStack} onFocus={preloadPreviewSessionStack} onClick={() => setShown(threadId, !pressed)}><ListIcon className="size-4" /></button></HintTooltip>}
    {(own.length > 0 || hasDevice) && <HintTooltip label={t(stageOpen ? "stage.exit" : "stage.enter")}><button type="button" data-stage-toggle="" ref={trackStageAvailable} className="flex size-7 items-center justify-center rounded-lg hover:bg-accent" aria-label={t("stage.enter")} aria-pressed={stageOpen} onPointerEnter={preloadStageMode} onFocus={preloadStageMode} onClick={() => setStage(threadId, !stageOpen)}><PresentationIcon className="size-4" /></button></HintTooltip>}
  </span>;
}
const EMPTY: readonly string[] = [];
