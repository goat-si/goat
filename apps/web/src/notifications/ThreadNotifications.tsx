// P5-N: mounts thread notifications for the workspace (v1 starts them at app start, routes/__root.tsx, with
// startThreadNotifications and startBackgroundThreadAnnouncements; BackgroundThreadAnnouncer.tsx:89-92 renders the live
// region): the coordinator over the host cards, the sound unlock v1 applyMode does (ThreadNotificationCoordinator.tsx:
// 715-747), the badge (the inbox count while desktop notifications are on) and the announcer's region.
import { useEffect, useMemo, useSyncExternalStore } from "react";
import { v1Notifications } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import { botRows, type HostState } from "../host/store.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { startThreadNotifications, type NotificationEnv } from "./coordinator.ts";
import { notificationPrefs } from "./prefs.ts";
import { setNotificationBadge } from "./badge.ts";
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
 * thread mode (the inbox's rule, App.tsx V1InboxScreen onOpenThread; structure/71: it lands where the dock answers it). */
export function openThreadPatch(threadId: string, state: Pick<HostState, "cards" | "bots">): Partial<UiState> {
  const card = state.cards[threadId];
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

export function ThreadNotifications({ ui, inboxCount }: { ui: UiStore; inboxCount: number }) {
  const client = useClient();
  const region = useMemo(() => v1Notifications.createLiveRegion(), []);
  const mode = useSyncExternalStore(v1Notifications.subscribe, v1Notifications.mode, v1Notifications.mode);

  useEffect(() => notificationPrefs.attach(client), [client]);

  useEffect(
    () =>
      startThreadNotifications({
        kit: v1Notifications,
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

  // The badge is the inbox number (PRD part6/health.md 알림), shown while desktop notifications are on (v1 ties its
  // badge to them, :725-733).
  useEffect(() => {
    setNotificationBadge(v1Notifications.hasDesktopNotifications(mode) ? inboxCount : 0);
  }, [mode, inboxCount]);

  // No role="status": Orca maps it to a status bar in Chromium and drops its updates (v1 BackgroundThreadAnnouncer.tsx:90).
  return <div ref={region.attach} aria-live="polite" data-thread-announcer="" style={HIDDEN} />;
}
