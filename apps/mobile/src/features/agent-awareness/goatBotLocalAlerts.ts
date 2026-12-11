import {
  allowsGoatBotAlert,
  attentionCursorKey,
  goatBotAttentionTitle,
  watchGoatBotAttention,
} from "@goat2/client-runtime/goatBot";
import type { EnvironmentId } from "@goat2/contracts";
import { type ChannelAttentionTarget } from "@goat2/contracts/channel-bot-attention";
import * as Notifications from "expo-notifications";
import { AppState, Platform } from "react-native";
import { Atom, AsyncResult, type AtomRegistry } from "effect/reactivity";

import { secureStore } from "../../persistence/namespaced-secure-store";
import { serverEnvironment } from "../../state/server";
import { channelEnvironment } from "../../state/channels";
import { mobilePreferencesAtom } from "../../state/preferences";
import { connectedEnvironmentIdsAtom, environmentPresentations } from "../../state/presentation";
import { environmentShell } from "../../state/shell";
import { environmentThreadShells } from "../../state/threads";
import { postAndroidLocalAlert } from "./androidNotifications";
import { readHostNotificationSettings } from "./hostNotificationSettingsReader";
import {
  allowsLiveThreadAlert,
  createLiveThreadAlertTracker,
  heldAlertStands,
  liveAlertChannelId,
  liveAlertCopy,
  liveAlertNotification,
  localAlertTiming,
  type LiveThreadAlert,
  type LiveThreadShellLike,
} from "./liveThreadAlerts";
import { promptForNotificationsOnce, type PromptOutcome } from "./notificationPermissionPrompt";
import { machinePushesToThisPhone } from "./penPushRuntime";

const localAlertsOn = (registry: AtomRegistry.AtomRegistry) => {
  const preferences = registry.get(mobilePreferencesAtom);
  return AsyncResult.isSuccess(preferences) && preferences.value.goatBotLocalAlerts !== false;
};

/**
 * Asks for notification permission once, the first time a paired computer is connected while the app is in front and
 * bot alerts on this device are on (notificationPermissionPrompt.ts). Stops once the phone has an answer.
 */
function startFirstNotificationPrompt(registry: AtomRegistry.AtomRegistry): () => void {
  let settled = false;
  let stopped = false;
  const done = (outcome: PromptOutcome) => outcome !== "channels-missing";
  const check = () => {
    if (settled || stopped) return;
    if (AppState.currentState !== "active") return;
    if (registry.get(connectedEnvironmentIdsAtom).length === 0 || !localAlertsOn(registry)) return;
    void promptForNotificationsOnce().then(
      (outcome) => {
        if (done(outcome)) settled = true;
      },
      (cause) => console.warn("Could not ask for notification permission", cause),
    );
  };
  const stopConnected = registry.subscribe(connectedEnvironmentIdsAtom, check, { immediate: true });
  const stopPreferences = registry.subscribe(mobilePreferencesAtom, check, { immediate: true });
  const appState = AppState.addEventListener("change", (state) => {
    if (state === "active") check();
  });
  return () => {
    stopped = true;
    stopConnected();
    stopPreferences();
    appState.remove();
  };
}

/**
 * Local alerts from a GOAT 2 computer, read from its live thread list (liveThreadAlerts.ts). Computers that serve the
 * older bot attention feed keep that feed alone, and computers whose pushes reach this phone keep their pushes alone
 * (those follow the computer's holds and presence), so the phone never alerts twice for one event.
 */
function watchLiveThreadAlerts(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  locale: () => string,
): () => void {
  const tracker = createLiveThreadAlertTracker();
  const ready = Atom.make((get) => {
    const config = get(environmentPresentations.presentationAtom(environmentId))?.serverConfig;
    if (config == null || config.environment.capabilities.goatBotAttention === true) return false;
    return get(environmentShell.stateValueAtom(environmentId)).status === "live";
  });
  let stopped = false;
  const holds = new Set<ReturnType<typeof setTimeout>>();
  const post = async (alert: LiveThreadAlert, copy: ReturnType<typeof liveAlertCopy>) => {
    const notification = liveAlertNotification(alert, copy);
    await Notifications.scheduleNotificationAsync({
      identifier: notification.identifier,
      content: { title: notification.title, body: notification.body, data: notification.data },
      trigger: Platform.OS === "android" ? { channelId: liveAlertChannelId(alert.kind) } : null,
    });
  };
  const cancelHolds = () => {
    for (const timer of holds) clearTimeout(timer);
    holds.clear();
  };
  // A held alert posts only if it still stands (heldAlertStands), alerts are still on and the computer still does not
  // push to this phone; a lost connection cancels it (cancelHolds).
  const postHeld = async (alert: LiveThreadAlert, until: "answered" | "seen", copy: ReturnType<typeof liveAlertCopy>) => {
    if (stopped || !localAlertsOn(registry)) return;
    const shell = shellsNow().find((candidate) => candidate.id === alert.threadId);
    if (!heldAlertStands(alert, until, shell)) return;
    if (await machinePushesToThisPhone(environmentId)) return;
    if (stopped || !(await Notifications.getPermissionsAsync()).granted) return;
    await post(alert, copy);
  };
  const present = async (shells: ReadonlyArray<LiveThreadShellLike>) => {
    const alerts = tracker.observe(environmentId, shells);
    if (alerts.length === 0 || !localAlertsOn(registry)) return;
    if (await machinePushesToThisPhone(environmentId)) return;
    if (!(await Notifications.getPermissionsAsync()).granted || stopped) return;
    const settings = await readHostNotificationSettings(registry, environmentId);
    const copy = liveAlertCopy(locale());
    const appActive = AppState.currentState === "active";
    for (const alert of alerts) {
      if (stopped || !allowsLiveThreadAlert(alert, settings, new Date())) continue;
      const timing = localAlertTiming(alert, settings, appActive);
      if (timing.kind === "hold") {
        const timer = setTimeout(() => {
          holds.delete(timer);
          void postHeld(alert, timing.until, copy).catch((cause) => console.warn("GOAT could not post an alert", cause));
        }, timing.ms);
        holds.add(timer);
        continue;
      }
      await post(alert, copy);
    }
  };
  const shellsNow = () =>
    registry
      .get(environmentThreadShells.quietThreadShellsAtom)
      .filter((shell) => shell.environmentId === environmentId) as unknown as ReadonlyArray<LiveThreadShellLike>;
  let stopShells = () => {};
  const stopReady = registry.subscribe(
    ready,
    (live) => {
      stopShells();
      cancelHolds();
      tracker.forget(environmentId);
      if (!live) {
        stopShells = () => {};
        return;
      }
      stopShells = registry.subscribe(
        environmentThreadShells.quietThreadShellsAtom,
        () => {
          void present(shellsNow()).catch((cause) => console.warn("GOAT could not post an alert", cause));
        },
        { immediate: true },
      );
    },
    { immediate: true },
  );
  return () => {
    stopped = true;
    cancelHolds();
    stopReady();
    stopShells();
  };
}

export function startMobileBotAttention(
  registry: AtomRegistry.AtomRegistry,
  focused: (target: ChannelAttentionTarget) => boolean,
  locale: () => string = () => "en",
) {
  const watches = new Map<EnvironmentId, () => void>();
  const watch = (environmentId: EnvironmentId) => {
    // Secure Store only accepts a restricted alphabet.
    const key = attentionCursorKey(environmentId).replaceAll("_", "_5F").replaceAll("%", "_");
    const enabled = Atom.make(
      (get) =>
        get(environmentPresentations.presentationAtom(environmentId))?.serverConfig?.environment
          .capabilities.goatBotAttention === true &&
        get(channelEnvironment.listBotAttention.permissionAtom(environmentId)),
    );
    let stop = () => {};
    const unsubscribe = registry.subscribe(
      enabled,
      (active) => {
        stop();
        stop = active
          ? watchGoatBotAttention({
              registry,
              channels: channelEnvironment,
              handoffFeed: serverEnvironment.decisionFeed(environmentId),
              environmentId,
              onError: (cause) => console.warn("GOAT Bot could not deliver an alert", cause),
              readCursor: async () => {
                const saved = await secureStore.getItem(key);
                const value = saved === null ? NaN : Number(saved);
                return Number.isSafeInteger(value) && value >= 0 ? value : undefined;
              },
              writeCursor: (value) => secureStore.setItem(key, String(value)),
              present: async (event, mode, active) => {
                if (!allowsGoatBotAlert(mode, event)) return;
                if (!localAlertsOn(registry)) return;
                if (!(await Notifications.getPermissionsAsync()).granted || !active()) return;
                if (AppState.currentState === "active" && focused(event)) return;
                const data = {
                  kind: "goat-bot-attention",
                  environmentId,
                  taskId: event.taskId,
                  botId: event.botId,
                  generation: event.generation,
                  ...(event.request === undefined ? {} : { request: event.request }),
                  ...(event.requestId === undefined ? {} : { requestId: event.requestId }),
                };
                const identifier = environmentId + ":" + event.eventId;
                const title = goatBotAttentionTitle(event);
                if (Platform.OS === "android" && postAndroidLocalAlert(identifier, title, data))
                  return;
                await Notifications.scheduleNotificationAsync({
                  identifier,
                  content: { title, data },
                  trigger: null,
                });
              },
            })
          : () => {};
      },
      { immediate: true },
    );
    const stopLive = watchLiveThreadAlerts(registry, environmentId, locale);
    return () => {
      unsubscribe();
      stop();
      stopLive();
    };
  };
  const releasePreferences = registry.mount(mobilePreferencesAtom);
  const stopPrompt = startFirstNotificationPrompt(registry);
  const unsubscribe = registry.subscribe(
    connectedEnvironmentIdsAtom,
    (ids) => {
      for (const [id, stop] of watches) {
        if (!ids.includes(id)) {
          stop();
          watches.delete(id);
        }
      }
      for (const id of ids) {
        if (!watches.has(id)) watches.set(id, watch(id));
      }
    },
    { immediate: true },
  );
  return () => {
    unsubscribe();
    stopPrompt();
    releasePreferences();
    for (const stop of watches.values()) stop();
    watches.clear();
  };
}
