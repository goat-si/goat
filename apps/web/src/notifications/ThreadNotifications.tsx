// P5-N: mounts thread notifications for the workspace (v1 starts them at app start, routes/__root.tsx, with
// startThreadNotifications and startBackgroundThreadAnnouncements; BackgroundThreadAnnouncer.tsx:89-92 renders the live
// region): the coordinator over the host cards, the sound unlock v1 applyMode does (ThreadNotificationCoordinator.tsx:
// 715-747), the badge (the inbox count while desktop notifications are on) and the announcer's region.
import { useEffect, useState, useSyncExternalStore } from "react";
import { v1Notifications } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import { botRows, type HostState } from "../host/store.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { startThreadNotifications, type NotificationEnv } from "./coordinator.ts";
import { startClientPresence } from "./clientPresence.ts";
import { activeInboxThreadId } from "../inbox/inboxSelection.ts";
import { notificationPrefs } from "./prefs.ts";
import { setNotificationBadge } from "./badge.ts";
import { watchNeedsYouCount } from "./needsYouBadge.ts";
import { openThreadPatch } from "./openThreadPatch.ts";
export { openThreadPatch };

/** Threads on screen: thread mode's thread; in inbox mode the selected detail thread; in bot mode the bot's chat, worker panel, and split thread. */
export function threadsOnScreen(ui: UiState, state: Pick<HostState, "cards" | "bots">): string[] {
  if (ui.mode === "threads") return ui.threadId ? [ui.threadId] : [];
  if (ui.mode === "inbox") {
    const selected = activeInboxThreadId();
    return selected ? [selected] : [];
  }
  if (ui.mode !== "bots") return [];
  const rows = botRows(state as HostState);
  const bot = rows.find((r) => r.botId === ui.botId) ?? rows.find((r) => r.role === "main");
  const ids: string[] = [];
  if (bot?.threadId) ids.push(bot.threadId);
  if (ui.panelOpen && ui.panelThreadId && !ids.includes(ui.panelThreadId)) ids.push(ui.panelThreadId);
  if (ui.splitThreadId && !ids.includes(ui.splitThreadId)) ids.push(ui.splitThreadId);
  return ids;
}

function domEnv(): NotificationEnv {
  return {
    now: () => Date.now(),
    focused: () => document.visibilityState === "visible" && document.hasFocus(),
    windows: () => (window.goat2Desktop?.platform ?? navigator.platform).toLowerCase().startsWith("win"),
    permission: () => (typeof Notification === "undefined" ? "unsupported" : Notification.permission),
    show: (title, options, onClick) => {
      try {
        const notification = new Notification(title, options);
        notification.addEventListener("click", onClick);
        return notification;
      } catch {
        // Some browsers expose Notification but reject desktop presentation (v1 :501-503).
        return null;
      }
    },
    reveal: () => {
      window.focus();
      void window.goat2Desktop?.revealWindow().catch(() => undefined);
    },
    onFocus: (listener) => {
      window.addEventListener("focus", listener);
      return () => window.removeEventListener("focus", listener);
    },
  };
}

const HIDDEN = { position: "absolute", width: 1, height: 1, margin: -1, padding: 0, overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap", border: 0 } as const;

export function ThreadNotifications({ ui }: { ui: UiStore }) {
  const client = useClient();
  // One region for the component's lifetime (v1 useLiveRegion keeps it in state the same way).
  const [region] = useState(() => v1Notifications.createLiveRegion());
  const { attach: attachRegion } = region;
  const mode = useSyncExternalStore(v1Notifications.subscribe, v1Notifications.mode, v1Notifications.mode);

  useEffect(() => notificationPrefs.attach(client), [client]);

  useEffect(() => {
    const stopNotif = startThreadNotifications({
      kit: v1Notifications,
      // The client itself: watchCards wakes it from host frames, also while the window is hidden or covered (no
      // animation frames then; S19), coalesced and with the changed cards only.
      source: client,
      env: domEnv(),
      threadAlerts: notificationPrefs.threadAlerts,
      botAlerts: notificationPrefs.botAlerts,
      hostNotifications: notificationPrefs.hostNotifications,
      openThreadIds: () => threadsOnScreen(ui.get(), client.getSnapshot().state),
      inboxFocused: () => ui.get().mode === "inbox",
      open: (threadId) => ui.set(openThreadPatch(threadId, client.getSnapshot().state)),
      announce: region.announce,
    });
    const stopPresence = startClientPresence({
      client,
      ui,
      openThreadIds: threadsOnScreen,
      isDesktop: () => Boolean(window.goat2Desktop),
      bannersDeliverable: () =>
        v1Notifications.hasDesktopNotifications(v1Notifications.mode()) &&
        typeof Notification !== "undefined" &&
        Notification.permission === "granted",
    });
    return () => {
      stopNotif();
      stopPresence();
    };
  }, [client, ui, region]);

  // v1 applyMode (:734-743): browsers need a gesture before audio plays later; Electron needs none.
  useEffect(() => {
    if (!v1Notifications.hasNotificationSound(mode)) return;
    if (window.goat2Desktop) v1Notifications.unlockAudio();
    document.addEventListener("pointerdown", v1Notifications.unlockAudio);
    document.addEventListener("keydown", v1Notifications.unlockAudio);
    return () => {
      document.removeEventListener("pointerdown", v1Notifications.unlockAudio);
      document.removeEventListener("keydown", v1Notifications.unlockAudio);
    };
  }, [mode]);

  // The OS dock/taskbar badge (PRD part6/health.md 알림) tracks everything waiting on the person across all cards while
  // desktop notifications are enabled (v1 ties its dock badge to them, :725-733). Turning off desktop notifications
  // clears only the OS dock badge; the system tray menu (desktop/trayMenuFeed.ts) reads host card needs-you counts
  // independently so "Needs you N" in the tray is never zeroed when OS banners are muted.
  useEffect(() => {
    if (!v1Notifications.hasDesktopNotifications(mode)) {
      setNotificationBadge(0);
      return;
    }
    return watchNeedsYouCount(client, setNotificationBadge);
  }, [client, mode]);

  // No role="status": Orca maps it to a status bar in Chromium and drops its updates (v1 BackgroundThreadAnnouncer.tsx:90).
  return <div ref={attachRegion} aria-live="polite" data-thread-announcer="" style={HIDDEN} />;
}
