// The agent screen card controls (Take over, Stop, Resume), shared by the floating cards (PreviewSessionStack.tsx) and
// Stage Mode (StageModeHost.tsx, Part 15 P15-4). Moved unchanged out of PreviewSessionStack.tsx.
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { HostClient } from "../host/client.ts";
import { toastManager } from "../components/ui/toast";
import { useWebT } from "../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { deriveThread } from "../host/store.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import {
  clearDesktopExplicitHumanTakeover,
  explicitTakeoverTabIdsForThread,
  noteExplicitBrowserTakeover,
} from "../browser/personHold.ts";
import {
  deviceAndroidResume,
  devicePause,
  devicePhysicalPause,
  devicePhysicalResume,
  deviceResume,
} from "../state/device.ts";
import {
  commandFailureMessage,
  isRealRuntimeTabId,
  resumeBrowserCard,
  resumeDeviceTarget,
  stopBrowserCard,
  stopDesktopComputerUse,
  stopDeviceTarget,
} from "./surfaceStopControls.ts";
import { holdDesktopThread, releaseDesktopThread, useDesktopHolds } from "./desktopHolds.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import "../i18n/groups/drawerView.ts";
import "../i18n/groups/surfaceView.ts";
import { deviceErrorText } from "../device/deviceErrorText.ts";

export function resumePhysicalDevice(
  card: PreviewCard,
  resume: typeof devicePhysicalResume,
  refresh: () => void,
  resumeAndroid?: typeof deviceAndroidResume,
  resumeOther?: typeof deviceResume,
) {
  return resumeDeviceTarget(
    {
      deviceId: card.deviceId,
      hostId: card.deviceHostId,
      platform: card.devicePlatform,
      physical: card.devicePhysical,
    },
    {
      resumePhysicalIos: resume,
      refresh,
      ...(resumeAndroid ? { resumePhysicalAndroid: resumeAndroid } : {}),
      ...(resumeOther ? { resumeDevice: resumeOther } : {}),
    },
  );
}

export interface PreviewCardControls {
  readonly takeOver: (card: PreviewCard) => void;
  readonly stop: (card: PreviewCard) => void;
  readonly resume: (card?: PreviewCard) => void;
  readonly reportError: (title: string, error: unknown) => void;
}

/** Take over, Stop and Resume for the cards of `threadId` (or every thread), with an error toast per action. */
export function usePreviewCardControls({
  client,
  stopped,
  threadId,
  refreshDevices,
}: {
  readonly client: HostClient | null;
  readonly stopped: boolean;
  readonly threadId?: string | undefined;
  readonly refreshDevices: () => void;
}): PreviewCardControls {
  const t = useWebT();
  const reportActionError = (title: string, error: unknown) => {
    const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
    toastManager.add({
      type: "error",
      title,
      description: deviceErrorText(detail),
    });
  };
  const reportTakeOverError = (error: unknown) => reportActionError(t("handoff.action.takeOver"), error);
  const reportStopError = (error: unknown) => reportActionError(t("previewSessions.stop"), error);
  const reportResumeError = (error: unknown) => reportActionError(t("previewSessions.resume"), error);
  const takeOver = (card: PreviewCard) => {
    if (card.kind === "browser") {
      // BR-PAUSE-02: Mark explicit human takeover immediately in both local hold state and main-process
      // Input.ts so ONLY explicit Hand back / Resume returns agent control; never swallow takeover failures.
      stopBrowserCard(card, client, reportTakeOverError);
      if (card.threadId) {
        const cardRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.threadId));
        if (card.tabId) {
          useRightPanelStore.getState().openBrowser(cardRef, card.tabId);
        } else {
          const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, cardRef);
          const firstBrowser = panel.surfaces.find((surface) => surface.kind === "preview");
          if (firstBrowser) {
            useRightPanelStore.getState().activateSurface(cardRef, firstBrowser.id);
          } else {
            useRightPanelStore.getState().openBrowser(cardRef, null);
          }
        }
      }
      return;
    }
    if (card.kind === "device") {
      const targetThreadId = card.threadId || threadId;
      if (targetThreadId && card.deviceId) {
        const cardRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(targetThreadId));
        useRightPanelStore.getState().openDevice(cardRef, {
          hostId: card.deviceHostId ?? "local",
          deviceId: card.deviceId,
          platform: card.devicePlatform ?? "ios",
          name: card.target,
        });
      }
      return;
    }
    if (!client || card.kind !== "desktop") return;
    const threadView = card.threadId ? client.getSnapshot().state.threads[card.threadId] : undefined;
    const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
    if (card.threadId && openHandoff && typeof client.command === "function") {
      void Promise.resolve(
        client.command({ type: "handoff_take_over", threadId: card.threadId, requestId: openHandoff.requestId }),
      ).then(
        (res) => {
          if (res && typeof res === "object" && "ok" in res && res.ok === false) {
            reportTakeOverError(commandFailureMessage(res, t("surfaceView.takeOverDesktopFailed")));
          }
        },
        reportTakeOverError,
      );
      return;
    }
    // An explicit Take over keeps the run alive (SOFT_PAUSE): the person holds this app until Resume hands it back.
    if (card.threadId && holdDesktopThread(card.threadId, client, reportTakeOverError, undefined, card.machine)) return;
    stopDesktopComputerUse(client, "Taken over by you", reportTakeOverError, card.machine);
  };
  const stop = (card: PreviewCard) => {
    if (card.kind === "desktop") {
      stopDesktopComputerUse(client, "Stopped by user", reportStopError, card.machine);
      return;
    }
    if (card.kind === "browser") {
      stopBrowserCard(card, client, reportStopError);
      return;
    }
    if (card.kind === "device") {
      try {
        const pending = stopDeviceTarget(
          {
            deviceId: card.deviceId,
            hostId: card.deviceHostId,
            platform: card.devicePlatform,
            physical: card.devicePhysical,
          },
          { pausePhysicalIos: devicePhysicalPause, pauseDevice: devicePause },
        );
        if (pending) {
          void Promise.resolve(pending).then((res) => {
            if (res && typeof res === "object" && "ok" in res && res.ok === false) {
              reportStopError(commandFailureMessage(res, t("drawerView.pauseDeviceFailed")));
            }
          }, reportStopError);
        }
      } catch (error) {
        reportStopError(error);
      }
      return;
    }
    if (!client || !card.threadId || typeof client.command !== "function") return;
    void Promise.resolve(client.command({ type: "stop_thread", threadId: card.threadId })).catch(reportStopError);
  };
  const resume = (card?: PreviewCard) => {
    if (card?.kind === "browser") {
      resumeBrowserCard(card, client, reportResumeError);
      return;
    }
    if (card?.kind === "device") {
      try {
        const pending = resumePhysicalDevice(
          card,
          devicePhysicalResume,
          refreshDevices,
          deviceAndroidResume,
          deviceResume,
        );
        if (pending) {
          void Promise.resolve(pending).then((res) => {
            if (res && typeof res === "object" && "ok" in res && res.ok === false) {
              reportResumeError(commandFailureMessage(res, t("surfaceView.resumeDeviceFailed")));
            }
          }, reportResumeError);
        }
      } catch (error) {
        reportResumeError(error);
      }
      return;
    }
    const targetThreadId = card?.threadId ?? threadId;
    if (card?.kind === "desktop" && targetThreadId && useDesktopHolds.getState().held[targetThreadId]) {
      releaseDesktopThread(targetThreadId, client, reportResumeError, card.machine);
      // A remote hold never resumes the local host; a local emergency stop on top of the hold still resumes below.
      if (card.machine || !stopped) return;
    }
    if (targetThreadId) {
      for (const tabId of explicitTakeoverTabIdsForThread(targetThreadId)) {
        noteExplicitBrowserTakeover(targetThreadId, tabId, false);
        if (isRealRuntimeTabId(tabId)) {
          void clearDesktopExplicitHumanTakeover(tabId, reportResumeError);
        }
      }
    }
    if (!client) return;
    if (card?.machine && typeof client.command === "function") {
      void Promise.resolve(client.command({ type: "resume_computer_use", machine: card.machine } as never))
        .then((res) => {
          if (res && !res.ok) reportResumeError(new Error(res.error?.message ?? t("surfaceView.resumeComputerUseFailed")));
        })
        .catch(reportResumeError);
      return;
    }
    void Promise.resolve(client.resumeComputerUse()).catch(reportResumeError);
  };
  return { takeOver, stop, resume, reportError: reportActionError };
}
