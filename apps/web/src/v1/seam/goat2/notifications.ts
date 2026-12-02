// GOAT 2 seam (lane P5-N): the lifted v1 notification pieces GOAT 2's coordinator (apps/web/src/notifications) uses, behind
// @v1/surfaces: v1's four modes, sounds and tag hash (threadNotifications.ts), the completion / attention gate
// (components/ThreadNotificationCoordinator.logic.ts) and the background announcement fold
// (components/backgroundThreadAnnouncement.ts), all verbatim lifts; the mode is v1's client setting notificationMode,
// kept in this browser by the seam's client settings (hooks/useSettings.ts).
import { getClientSettings, subscribeClientSettings, updateClientSettings } from "../hooks/useSettings";
import {
  clientModeToDeliveryMode,
  deliveryModeToClientMode,
  notificationPrefs,
} from "../../../notifications/prefs.ts";
import { unlockPresetNotificationAudio } from "../../../notifications/soundPresets.ts";
import {
  hasDesktopNotifications,
  hasNotificationSound,
  NOTIFICATION_MODE_LABELS,
  playNotificationSound,
  threadNotificationTag,
  unlockNotificationAudio,
} from "../../threadNotifications";
import { createThreadNotificationGate } from "../../components/ThreadNotificationCoordinator.logic";
import { nextBackgroundThreadAnnouncement } from "../../components/backgroundThreadAnnouncement";
import { createLiveRegion } from "../../hooks/useLiveRegion";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import type * as Api from "./surfaces.types.ts";

let modeSourceBound = false;

export function ensureNotificationModeSynced(): void {
  if (modeSourceBound) return;
  modeSourceBound = true;
  notificationPrefs.attachModeSource({
    get: () => clientModeToDeliveryMode(getClientSettings().notificationMode),
    set: (mode) => {
      void updateClientSettings({ notificationMode: deliveryModeToClientMode(mode) });
    },
    subscribe: subscribeClientSettings,
  });
}

ensureNotificationModeSynced();

export const v1Notifications: typeof Api.v1Notifications = {
  mode: () => getClientSettings().notificationMode,
  setMode: (mode) => updateClientSettings({ notificationMode: mode }),
  subscribe: subscribeClientSettings,
  modeLabels: NOTIFICATION_MODE_LABELS,
  hasDesktopNotifications,
  hasNotificationSound,
  playSound: playNotificationSound,
  unlockAudio: () => {
    unlockNotificationAudio();
    unlockPresetNotificationAudio();
  },
  tag: (threadId) => threadNotificationTag(GOAT2_ENVIRONMENT_ID, threadId as Parameters<typeof threadNotificationTag>[1]),
  createGate: createThreadNotificationGate,
  nextBackgroundAnnouncement: (memory, threads, openThreadKey) =>
    nextBackgroundThreadAnnouncement(
      memory as Parameters<typeof nextBackgroundThreadAnnouncement>[0],
      threads as unknown as Parameters<typeof nextBackgroundThreadAnnouncement>[1],
      openThreadKey,
    ),
  createLiveRegion,
};
