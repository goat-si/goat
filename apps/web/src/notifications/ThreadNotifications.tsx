// Workspace notifications use host cards with the v1 sound and badge rules (ThreadNotificationCoordinator.tsx:715-747).
import { useEffect, useState, useSyncExternalStore } from "react";
import { v1Notifications } from "../surfaces.shell.ts";
import { useDocumentListener } from "../hooks/useGlobalListener.ts";
import { useClient } from "../host/HostProvider.tsx";
import { botThreadKey } from "../host/cardSelectors.ts";
import { botRows, type HostState } from "../host/store.ts";
import { poolMainReaderFor, poolMainRows, type PoolSnapshot } from "../bot-home/poolMainBot.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { deferredDialog } from "../deferredDialog.ts";
import { alertBursts } from "./alertBurst.ts";
import type { AlertBurstBannerProps } from "./AlertBurstBanner.tsx";
import { startThreadNotifications, type NotificationEnv } from "./coordinator.ts";
import { startClientPresence } from "./clientPresence.ts";
import { activeInboxThreadId } from "../inbox/inboxSelection.ts";
import { notificationPrefs } from "./prefs.ts";
import { setNotificationBadge } from "./badge.ts";
import { watchNeedsYouCount } from "./needsYouBadge.ts";
import { openThreadPatch } from "./openThreadPatch.ts";
export { openThreadPatch };

/** Count visible bot chats, worker panels and split threads, using the machine-scoped key for a remote main bot. */
export function threadsOnScreen(ui: UiState, state: Pick<HostState, "cards" | "bots" | "cardsCaughtUp">, poolMain: PoolSnapshot = null): string[] {
  if (ui.mode === "threads") return ui.threadId ? [ui.threadId] : [];
  if (ui.mode === "inbox") {
    const selected = activeInboxThreadId();
    return selected ? [selected] : [];
  }
  if (ui.mode !== "bots") return [];
  const rows = poolMain ? poolMainRows(state.cards, poolMain) : botRows(state);
  // Match usePoolSelection by waiting for the selected bot while the local roster loads.
  const waiting = !poolMain && !state.cardsCaughtUp && Boolean(ui.botId);
  const bot = rows.find((r) => r.botId === ui.botId) ?? (waiting ? undefined : rows.find((r) => r.role === "main"));
  const ids: string[] = [];
  const key = bot && botThreadKey(bot);
  if (key) ids.push(key);
  if (ui.panelOpen && ui.panelThreadId && !ids.includes(ui.panelThreadId)) ids.push(ui.panelThreadId);
  if (ui.splitThreadId && !ids.includes(ui.splitThreadId)) ids.push(ui.splitThreadId);
  return ids;
}

/** A notification id the desktop main process takes as a Windows toast tag (<= 64 safe chars): the tag itself when it fits. */
export function desktopNotificationId(tag: string): string {
  if (/^[A-Za-z0-9._:-]{1,64}$/u.test(tag)) return tag;
  let hash = 0x811c9dc5;
  for (let i = 0; i < tag.length; i++) hash = Math.imul(hash ^ tag.charCodeAt(i), 0x01000193) >>> 0;
  return "n-" + hash.toString(16) + "-" + tag.length.toString(36);
}

/** Desktop notifications survive reloads and support cross-device dismissal. Use DOM notifications elsewhere. */
function domEnv(open: (threadId: string) => void): { readonly env: NotificationEnv; readonly dispose: () => void } {
  const bridge = window.goat2Desktop;
  const reveal = () => {
    window.focus();
    void bridge?.revealWindow().catch(() => undefined);
  };
  const clicks = new Map<string, () => void>();
  const stopClicks = bridge?.showNotification
    ? bridge.onNotificationClick?.(({ id, threadId }) => {
        const onClick = clicks.get(id);
        clicks.delete(id);
        if (onClick) return onClick();
        // A banner shown before this page loaded: open its thread.
        reveal();
        open(threadId);
      })
    : undefined;
  const env: NotificationEnv = {
    now: () => Date.now(),
    focused: () => document.visibilityState === "visible" && document.hasFocus(),
    windows: () => (bridge?.platform ?? navigator.platform).toLowerCase().startsWith("win"),
    permission: () => (typeof Notification === "undefined" ? "unsupported" : Notification.permission),
    show: (title, options, onClick) => {
      if (bridge?.showNotification && options.threadId) {
        const id = desktopNotificationId(options.tag);
        clicks.set(id, onClick);
        const { body, silent, requireInteraction, threadId, ask } = options;
        void bridge.showNotification({ id, title, body, silent, requireInteraction, threadId, ask }).catch(() => undefined);
        return {
          close: () => {
            clicks.delete(id);
            void bridge.closeNotification?.(id).catch(() => undefined);
          },
        };
      }
      try {
        const notification = new Notification(title, options);
        notification.addEventListener("click", onClick);
        return notification;
      } catch {
        // Some browsers expose Notification but reject desktop presentation (v1 :501-503).
        return null;
      }
    },
    reveal,
    onFocus: (listener) => {
      window.addEventListener("focus", listener);
      return () => window.removeEventListener("focus", listener);
    },
    dismiss: (threadId, kind) => void bridge?.dismissNotifications?.(threadId, kind).catch(() => undefined),
  };
  return { env, dispose: () => stopClicks?.() };
}

const AlertBurstBanner = deferredDialog<AlertBurstBannerProps>(
  () => import("./AlertBurstBanner.tsx").then((m) => m.AlertBurstBanner), (props) => props.burst !== null, (props) => alertBursts.dismiss(props.now()));

const HIDDEN = { position: "absolute", width: 1, height: 1, margin: -1, padding: 0, overflow: "hidden", clip: "rect(0 0 0 0)", whiteSpace: "nowrap", border: 0 } as const;

/** The notification mode; in the desktop app a mode with sound unlocks the audio as soon as it is on. */
function subscribeMode(changed: () => void): () => void {
  let unlocked = false;
  const unlock = () => {
    const sound = v1Notifications.hasNotificationSound(v1Notifications.mode());
    if (sound && !unlocked && window.goat2Desktop) v1Notifications.unlockAudio();
    unlocked = sound;
  };
  unlock();
  return v1Notifications.subscribe(() => {
    unlock();
    changed();
  });
}

export function ThreadNotifications({ ui }: { ui: UiStore }) {
  const client = useClient();
  // One region for the component's lifetime (v1 useLiveRegion keeps it in state the same way).
  const [region] = useState(() => v1Notifications.createLiveRegion());
  const { attach: attachRegion } = region;
  const burst = useSyncExternalStore(alertBursts.subscribe, alertBursts.get, alertBursts.get);
  const mode = useSyncExternalStore(subscribeMode, v1Notifications.mode, v1Notifications.mode);

  useEffect(() => notificationPrefs.attach(client), [client]);

  useEffect(() => {
    const poolMain = () => poolMainReaderFor(client).snapshot();
    const open = (threadId: string) => ui.set(openThreadPatch(threadId, client.getSnapshot().state, poolMain()));
    const port = domEnv(open);
    const stopNotif = startThreadNotifications({
      kit: v1Notifications,
      // watchCards coalesces changed cards even in hidden windows where animation frames stop.
      source: client,
      env: port.env,
      threadAlerts: notificationPrefs.threadAlerts,
      botAlerts: notificationPrefs.botAlerts,
      hostNotifications: notificationPrefs.hostNotifications,
      openThreadIds: () => threadsOnScreen(ui.get(), client.getSnapshot().state, poolMain()),
      inboxFocused: () => ui.get().mode === "inbox",
      open,
      announce: region.announce,
    });
    const stopPresence = startClientPresence({
      client,
      ui,
      subscribeRoster: (onChange) => {
        const stopPool = poolMainReaderFor(client).subscribe(onChange);
        // After a restart, profiles and roster readiness can arrive after cards. Refresh presence for both.
        const roster = () => { const { bots, cardsCaughtUp } = client.getSnapshot().state; return { bots, cardsCaughtUp }; };
        let seen = roster();
        const stopLocal = client.subscribe(() => {
          const next = roster();
          if (next.bots === seen.bots && next.cardsCaughtUp === seen.cardsCaughtUp) return;
          seen = next;
          onChange();
        });
        return () => { stopLocal(); stopPool(); };
      },
      openThreadIds: (uiState, state) => threadsOnScreen(uiState, state, poolMain()),
      isDesktop: () => Boolean(window.goat2Desktop),
      bannersDeliverable: () =>
        v1Notifications.hasDesktopNotifications(v1Notifications.mode()) &&
        typeof Notification !== "undefined" &&
        Notification.permission === "granted",
    });
    return () => {
      stopNotif();
      stopPresence();
      port.dispose();
    };
  }, [client, ui, region]);

  // v1 applyMode (:734-743): browsers need a gesture before audio plays later; Electron needs none (subscribeMode).
  const sound = v1Notifications.hasNotificationSound(mode);
  const unlockAudio = () => v1Notifications.unlockAudio();
  useDocumentListener("pointerdown", unlockAudio, { enabled: sound });
  useDocumentListener("keydown", unlockAudio, { enabled: sound });

  // The OS badge follows desktop notifications and the "Only my agents" filter.
  // The bell, tray and Inbox count all pending requests independently.
  useEffect(() => {
    if (!v1Notifications.hasDesktopNotifications(mode)) {
      setNotificationBadge(0);
      return;
    }
    return watchNeedsYouCount(client, setNotificationBadge, { get: notificationPrefs.agentAlertScope, subscribe: notificationPrefs.subscribe });
  }, [client, mode]);

  // No role="status": Orca maps it to a status bar in Chromium and drops its updates (v1 BackgroundThreadAnnouncer.tsx:90).
  return (
    <>
      <div ref={attachRegion} aria-live="polite" data-thread-announcer="" style={HIDDEN} />
      <AlertBurstBanner burst={burst} now={Date.now} />
    </>
  );
}
