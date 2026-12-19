import {
  allowsGoatBotAlert,
  attentionCursorKey,
  goatBotAttentionTitle,
  watchGoatBotAttention,
} from "@goat2/client-runtime/goatBot";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";
import type { ChannelAttentionEvent } from "@goat2/contracts/channel-bot-attention";
import * as Notifications from "expo-notifications";
import { AppState, Platform } from "react-native";
import { Atom, AsyncResult, type AtomRegistry } from "effect/reactivity";

import { secureStore } from "../../persistence/namespaced-secure-store";
import { serverEnvironment } from "../../state/server";
import { channelEnvironment } from "../../state/channels";
import { lockScreenPreviewOf, mobilePreferencesAtom } from "../../state/preferences";
import { connectedEnvironmentIdsAtom, environmentPresentations } from "../../state/presentation";
import { environmentThreadShells } from "../../state/threads";
import { postAndroidLocalAlert } from "./androidNotifications";
import { watchHostPhoneAlerts } from "./hostPhoneAlerts";
import {
  claimAlertEvent,
  formatPrivateLocalTitleBody,
  phoneAlertChannelId,
  phoneAlertCopy,
  phoneAlertNotification,
  phoneShowsAlert,
  type LockScreenPreview,
  type PhoneAlert,
} from "./phoneAlerts";
import { promptForNotificationsOnce, type PromptOutcome } from "./notificationPermissionPrompt";
import { machinePushesToThisPhone } from "./penPushRuntime";
import {
  botAttentionFatigueInput,
  evaluateMobileNotificationFatigue,
  shouldPostLocalAlert,
} from "./notificationFatiguePolicy";

const localAlertsOn = (registry: AtomRegistry.AtomRegistry) => {
  const preferences = registry.get(mobilePreferencesAtom);
  return AsyncResult.isSuccess(preferences) && preferences.value.goatBotLocalAlerts !== false;
};

const lockScreenPreview = (registry: AtomRegistry.AtomRegistry): LockScreenPreview =>
  lockScreenPreviewOf(registry.get(mobilePreferencesAtom));

/** The older feed's kinds as the alert kinds the shared wording knows. */
const attentionAlertKind = (kind: ChannelAttentionEvent["kind"]) =>
  kind === "failed" ? "turn_failed" : kind === "finished" ? "turn_completed" : "needs_you";

/**
 * The older feed's local alert: its words come from formatPrivateLocalTitleBody like every other local alert, and its
 * data keeps only the opaque ids that tap routing and cross-device dismissal read (notificationPayload.ts,
 * notificationDismissSync.ts), never the request object the feed carries.
 */
export function botAttentionLocalAlert(
  environmentId: EnvironmentId,
  event: ChannelAttentionEvent,
  mode: LockScreenPreview,
  locale: string,
) {
  const requestId = event.requestId ?? event.request?.requestId;
  const threadId = event.request?.threadId;
  return {
    identifier: environmentId + ":" + event.eventId,
    ...formatPrivateLocalTitleBody(
      mode,
      { kind: attentionAlertKind(event.kind), heading: goatBotAttentionTitle(event) },
      phoneAlertCopy(locale),
    ),
    data: {
      kind: "goat-bot-attention",
      environmentId,
      botId: event.botId,
      taskId: event.taskId,
      generation: event.generation,
      ...(requestId === undefined ? {} : { requestId }),
      ...(threadId === undefined ? {} : { threadId }),
    },
  };
}

/**
 * While the person is in the app no alert drops over it (owner 2026-12-12): the app already shows replies, finished
 * turns and asks live, and its presence keeps the computer from pushing the thread in front.
 */
const inApp = () => AppState.currentState === "active";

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
 * Alerts from a GOAT 2 computer: the computer decides each one with its full rules (output gate, bot alert mode,
 * finished-turn mode, quiet hours, desktop hold and presence) and sends it to this phone's socket (phone_alerts/1,
 * hostPhoneAlerts.ts); the phone only shows it (phoneShowsAlert: in the background with a registration at the
 * computer's relay the push shows it instead, and the computer resends it with viaPush false when the push missed a
 * device). Computers that serve the older bot attention feed keep that feed alone.
 */
function watchComputerAlerts(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  locale: () => string,
): () => void {
  let stopped = false;
  const show = async (alert: PhoneAlert) => {
    if (stopped || inApp() || !localAlertsOn(registry)) return;
    const pushRegistered = alert.viaPush && (await machinePushesToThisPhone(environmentId));
    if (!phoneShowsAlert(alert, { appActive: inApp(), pushRegistered })) return;
    if (stopped || inApp() || !(await Notifications.getPermissionsAsync()).granted) return;
    if (!claimAlertEvent(alert.eventId)) return;
    // One keyed read: the thread's title, without a request.
    const thread = registry.get(
      environmentThreadShells.quietThreadShellAtom(scopeThreadRef(environmentId, ThreadId.make(alert.threadId))),
    );
    const notification = phoneAlertNotification(
      environmentId,
      alert,
      { title: thread?.title ?? "" },
      phoneAlertCopy(locale()),
      lockScreenPreview(registry),
    );
    await Notifications.scheduleNotificationAsync({
      identifier: notification.identifier,
      content: { title: notification.title, body: notification.body, data: notification.data },
      trigger: Platform.OS === "android" ? { channelId: phoneAlertChannelId(alert.kind) } : null,
    });
  };
  // The older attention feed serves its computers' bot alerts (startMobileBotAttention below); everything else
  // reads the computer's own alert decisions.
  const goat2 = Atom.make((get) => {
    const config = get(environmentPresentations.presentationAtom(environmentId))?.serverConfig;
    return config != null && config.environment.capabilities.goatBotAttention !== true;
  });
  let stopAlerts = () => {};
  const stopGoat2 = registry.subscribe(
    goat2,
    (served) => {
      stopAlerts();
      stopAlerts = served
        ? watchHostPhoneAlerts(registry, environmentId, (alert) => {
            void show(alert).catch((cause) => console.warn("GOAT could not show an alert", cause));
          })
        : () => {};
    },
    { immediate: true },
  );
  return () => {
    stopped = true;
    stopGoat2();
    stopAlerts();
  };
}

export function startMobileBotAttention(
  registry: AtomRegistry.AtomRegistry,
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
                if (inApp()) return;
                if (
                  !shouldPostLocalAlert(
                    evaluateMobileNotificationFatigue(
                      botAttentionFatigueInput({
                        environmentId,
                        eventId: event.eventId,
                        botId: event.botId,
                        taskId: event.taskId,
                        kind: event.kind,
                        ...(event.requestId === undefined ? {} : { requestId: event.requestId }),
                      }),
                    ),
                  )
                )
                  return;
                const { identifier, title, body, data } = botAttentionLocalAlert(
                  environmentId,
                  event,
                  lockScreenPreview(registry),
                  locale(),
                );
                // The native Android path has a title line only.
                const line = body.length === 0 ? title : title + " · " + body;
                if (Platform.OS === "android" && postAndroidLocalAlert(identifier, line, data))
                  return;
                await Notifications.scheduleNotificationAsync({
                  identifier,
                  content: { title, ...(body.length === 0 ? {} : { body }), data },
                  trigger: null,
                });
              },
            })
          : () => {};
      },
      { immediate: true },
    );
    const stopLive = watchComputerAlerts(registry, environmentId, locale);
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
