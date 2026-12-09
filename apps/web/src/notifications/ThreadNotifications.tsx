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
import { notificationPrefs } from "./prefs.ts";
import { setNotificationBadge } from "./badge.ts";
import { watchNeedsYouCount } from "./needsYouBadge.ts";
import { notificationRoute } from "./cards.ts";

/** Threads on screen: thread mode's thread; in bot mode the bot's chat and the worker open in the right panel. */
export function threadsOnScreen(ui: UiState, state: Pick<HostState, "cards" | "bots">): string[] {
  if (ui.mode === "threads") return ui.threadId ? [ui.threadId] : [];
  if (ui.mode !== "bots") return [];
  const rows = botRows(state as HostState);
  const bot = rows.find((r) => r.botId === ui.botId) ?? rows.find((r) => r.role === "main");
  const ids = bot?.threadId ? [bot.threadId] : [];
  if (ui.panelOpen && ui.panelThreadId) ids.push(ui.panelThreadId);
  return ids;
}

/** Where a notification opens a thread: a bot's own thread in bot home; work under a bot in that bot's home with the
 * worker in the right panel (v1 opens the bot with that task, GoatBotAttentionNotifier.tsx:108-125); any other thread in
 * thread mode (the inbox's rule, App.tsx V1InboxScreen onOpenThread; docs/structure/71: it lands where the dock answers it). */
export function openThreadPatch(threadId: string, state: Pick<HostState, "cards" | "bots">): Partial<UiState> {
  const card = state.cards[threadId];
  // Bot profiles are local. A relayed worker or bot opens in its owning thread view.
  if (card?.machine) return { mode: "threads", threadId };
  const route = card ? notificationRoute(card, state.cards, state.bots) : null;
  if (route?.kind === "bot") {
    return route.own
      ? { mode: "bots", botId: route.botId, panelThreadId: null }
      : { mode: "bots", botId: route.botId, panelThreadId: threadId, panelOpen: true };
  }
  const bot = botRows(state as HostState).find((r) => r.threadId === threadId);
  return bot ? { mode: "bots", botId: bot.botId, panelThreadId: null } : { mode: "threads", threadId };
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

  useEffect(
    () =>
      startThreadNotifications({
        kit: v1Notifications,
        // The client itself: watchCards wakes it from host frames, also while the window is hidden or covered (no
        // animation frames then; S19), coalesced and with the changed cards only.
        source: client,
        env: domEnv(),
        threadAlerts: notificationPrefs.threadAlerts,
        botAlerts: notificationPrefs.botAlerts,
        openThreadIds: () => threadsOnScreen(ui.get(), client.getSnapshot().state),
        open: (threadId) => ui.set(openThreadPatch(threadId, client.getSnapshot().state)),
        announce: region.announce,
      }),
    [client, ui, region],
  );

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
