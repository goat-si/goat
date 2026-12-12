import { resolveBotAttentionDecision } from "@goat2/client-runtime/goatBot";
import { serverEnvironment } from "../../state/server";
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, MAIN_BOT_ID } from "@goat2/contracts";
import { type ChannelAttentionTarget } from "@goat2/contracts/channel-bot-attention";
import { channelEnvironment } from "../../state/channels";
import { environmentCatalog } from "../../connection/catalog";
import { environmentPresentations } from "../../state/presentation";
import { Atom } from "effect/reactivity";
import { resolveMobileBotAttentionLink } from "./goatBotAttentionLink";
import { startMobileBotAttention } from "./goatBotLocalAlerts";
import { useContext, useEffect, useLayoutEffect, useRef } from "react";
import * as Notifications from "expo-notifications";
import { mobileGoatBotHomeEnvironmentIdAtom } from "../../state/goatBotHomeEnvironment";
import { useAtomCommand } from "../../state/use-atom-command";
import { useLinkTo, type NavigationState } from "@react-navigation/native";
import { AppState, Platform } from "react-native";

import { useFormattingLocale } from "../../i18n/safeGT";
import { isHomeInboxTabActive } from "../workspace/connection-surface";
import { setAndroidThreadOnScreen } from "./androidNotifications";
import { subscribeBotChatOnScreen, threadOnScreenWith } from "./botChatOnScreen";
import { type Doorbell, doorbellTapRoute } from "./doorbell";
import { foregroundNotificationBehavior } from "./foregroundNotificationBehavior";
import { sharedNotificationFatiguePolicy } from "./notificationFatiguePolicy";
import { buildMobilePresencePayload, sendMobileClientPresenceCommand } from "./mobilePresence";
import { startMobileNotificationDismissSync } from "./mobileNotificationDismissRuntime";
import { startLocalAgentActivityLazily } from "./localAgentActivityRuntime";
import { routeAgentNotificationResponseOnce, threadDeepLinkOnScreen } from "./notificationPayload";
import { consumeLastAgentNotificationResponse } from "./notificationResponseConsumer";
import { notePushChannelsReady, startPenPushRegistration } from "./penPushRuntime";
import { pushRepeatsShownAlert } from "./phoneAlerts";
import { ensureGoatPushChannels } from "./pushChannels";

const HIDDEN: Notifications.NotificationBehavior = {
  shouldShowBanner: false,
  shouldShowList: false,
  shouldPlaySound: false,
  shouldSetBadge: false,
};

// A cold-start tap may come before the paired machines load; past this the doorbell opens its fallback screen.
const DOORBELL_CATALOG_WAIT_MS = 5_000;

// Loaded on first use so the Live Activity and Watch modules stay out of the startup graph.
const loadLocalAgentActivity = () =>
  import("./localAgentActivityApp").then((module) => module.startAppLocalAgentActivity);

function screenTask(state: NavigationState): ReactNavigation.RootParamList["GoatBot"] | undefined {
  const route = state.routes[state.index];
  return route?.name === "GoatBot"
    ? (route.params as ReactNavigation.RootParamList["GoatBot"])
    : undefined;
}

export function useAgentNotificationNavigation(
  pathname: string,
  navigationState: NavigationState,
): void {
  const registry = useContext(RegistryContext);
  const sendPresence = useAtomCommand(sendMobileClientPresenceCommand, { reportFailure: false });
  const activeTask = useRef(screenTask(navigationState));
  const linkTo = useLinkTo();
  const handledResponseIds = useRef(new Set<string>());
  const deepLinkOnScreen = useRef<string | null>(null);
  const routeKindRef = useRef<"decisions" | "home" | "other">("other");
  const locale = useFormattingLocale();
  const localeRef = useRef(locale);
  useLayoutEffect(() => {
    localeRef.current = locale;
  }, [locale]);
  useLayoutEffect(() => {
    activeTask.current = screenTask(navigationState);
    const thread = threadDeepLinkOnScreen(pathname);
    deepLinkOnScreen.current = thread;
    const activeRoute = navigationState.routes[navigationState.index];
    routeKindRef.current =
      pathname === "/decisions" || activeRoute?.name === "Decisions"
        ? "decisions"
        : activeRoute?.name === "Home"
          ? "home"
          : "other";
    setAndroidThreadOnScreen(threadOnScreenWith(thread));
  }, [pathname, navigationState]);

  useEffect(() => {
    const emitPresence = (appActive: boolean) => {
      const onInboxScreen =
        routeKindRef.current === "decisions" ||
        (routeKindRef.current === "home" && isHomeInboxTabActive());
      const catalog = registry.get(environmentCatalog.catalogValueAtom);
      if (!catalog.isReady) return;
      for (const environmentId of catalog.entries.keys()) {
        const phase = registry.get(
          environmentPresentations.presentationAtom(environmentId),
        )?.connection.phase;
        if (phase !== "connected") continue;
        const payload = buildMobilePresencePayload({
          environmentId,
          appActive,
          threadOnScreen: threadOnScreenWith(deepLinkOnScreen.current),
          onInboxScreen,
        });
        void sendPresence({ environmentId, input: payload });
      }
    };
    emitPresence(AppState.currentState === "active");
    const appStateSub = AppState.addEventListener("change", (nextState) => {
      emitPresence(nextState === "active");
    });
    // Opening or leaving a bot conversation changes the thread in front without a route change.
    const stopBotChat = subscribeBotChatOnScreen(() => {
      setAndroidThreadOnScreen(threadOnScreenWith(deepLinkOnScreen.current));
      emitPresence(AppState.currentState === "active");
    });
    Notifications.setNotificationHandler({
      handleNotification: (notification) => {
        const onInboxScreen =
          routeKindRef.current === "decisions" ||
          (routeKindRef.current === "home" && isHomeInboxTabActive());
        const behavior = foregroundNotificationBehavior(
          notification,
          threadOnScreenWith(deepLinkOnScreen.current),
          AppState.currentState === "active",
          onInboxScreen,
          sharedNotificationFatiguePolicy,
        );
        // One event, one banner: a push for an alert this phone already showed from the computer's socket stays
        // hidden, and a push shown first keeps the socket alert from showing (phoneAlerts.ts claimAlertEvent).
        return Promise.resolve(
          behavior.shouldShowBanner && pushRepeatsShownAlert(notification) ? HIDDEN : behavior,
        );
      },
    });
    return () => {
      appStateSub.remove();
      stopBotChat();
      Notifications.setNotificationHandler(null);
    };
  }, [registry, sendPresence, pathname, navigationState]);

  useEffect(() => {
    const channels = ensureGoatPushChannels(Platform.OS, locale, Notifications).then((ok) => {
      if (!ok && Platform.OS === "android") console.warn("Could not set up the GOAT push channels");
      return ok;
    });
    // Android 13+ shows the notification permission prompt only once a channel exists.
    notePushChannelsReady(channels);
  }, [locale]);

  useEffect(() => startPenPushRegistration(), []);

  // oxlint-disable-next-line goat/react-effect-budget -- Keep one cross-device dismissal, silent push, and badge sync coordinator mounted for the app session.
  useEffect(
    () =>
      startMobileNotificationDismissSync(registry, () => ({
        threadOnScreen: threadOnScreenWith(deepLinkOnScreen.current),
        onInboxScreen:
          routeKindRef.current === "decisions" ||
          (routeKindRef.current === "home" && isHomeInboxTabActive()),
      })),
    [registry],
  );

  // oxlint-disable-next-line goat/react-effect-budget -- Keep one native alert reader per connected environment.
  useEffect(
    () =>
      startMobileBotAttention(registry, (target) => {
        const task = activeTask.current;
        const environmentId =
          task?.attentionEnvironment ?? registry.get(mobileGoatBotHomeEnvironmentIdAtom);
        return (
          environmentId === target.environmentId &&
          (task?.botId ?? MAIN_BOT_ID) === target.botId &&
          task?.taskId === target.taskId
        );
      }, () => localeRef.current),
    [registry],
  );

  // oxlint-disable-next-line goat/react-effect-budget -- Keep one Live Activity and Watch feed for the app session.
  useEffect(
    () => startLocalAgentActivityLazily(registry, loadLocalAgentActivity),
    [registry],
  );

  useEffect(() => {
    const lifetime = new AbortController();
    let currentTap: AbortController | null = null;
    const resolveBotTarget = async (target: ChannelAttentionTarget) => {
      currentTap?.abort();
      const tap = new AbortController();
      currentTap = tap;
      const signal = tap.signal;
      const ready = Atom.make((get) => {
        const catalog = get(environmentCatalog.catalogValueAtom);
        if (!catalog.isReady) return null;
        if (!catalog.entries.has(target.environmentId)) return false;
        const connection = get(
          environmentPresentations.presentationAtom(target.environmentId),
        )?.connection;
        if (connection?.phase === "connected") return true;
        return connection?.failure?.kind === "blocked" || connection?.phase === "unsupported"
          ? false
          : null;
      });
      // On cold start the pairing catalog and socket grant are loaded asynchronously.
      const connected = await new Promise<boolean>((resolve) => {
        const abort = () => resolve(false);
        const unsubscribe = registry.subscribe(
          ready,
          (value) => {
            if (value !== null) resolve(value);
          },
          { immediate: true },
        );
        signal.addEventListener("abort", abort, { once: true });
        if (signal.aborted) abort();
        signal.addEventListener("abort", unsubscribe, { once: true });
      });
      tap.abort();
      if (!connected || lifetime.signal.aborted) return null;
      const href = await resolveMobileBotAttentionLink(
        registry,
        channelEnvironment,
        target,
        (request, task) =>
          resolveBotAttentionDecision(
            registry,
            {
              decisions: serverEnvironment,
              connected: (id) =>
                registry.get(environmentPresentations.presentationAtom(id))?.connection.phase ===
                "connected",
            },
            target.environmentId,
            task,
            request,
          ),
      );
      return currentTap !== tap || lifetime.signal.aborted ? null : href;
    };
    const readCatalog = () => registry.get(environmentCatalog.catalogValueAtom);
    const doorbellTap = { current: 0 };
    const routeDoorbell = async (doorbell: Doorbell) => {
      doorbellTap.current += 1;
      const tap = doorbellTap.current;
      const catalog = await new Promise<ReturnType<typeof readCatalog>>((resolve) => {
        const timer = setTimeout(() => finish(readCatalog()), DOORBELL_CATALOG_WAIT_MS);
        let unsubscribe: (() => void) | undefined;
        let done = false;
        function finish(value: ReturnType<typeof readCatalog>) {
          if (done) return;
          done = true;
          clearTimeout(timer);
          unsubscribe?.();
          lifetime.signal.removeEventListener("abort", onAbort);
          resolve(value);
        }
        function onAbort() {
          finish(readCatalog());
        }
        lifetime.signal.addEventListener("abort", onAbort, { once: true });
        unsubscribe = registry.subscribe(environmentCatalog.catalogValueAtom, (value) => {
          if (value.isReady) finish(value);
        });
        const now = readCatalog();
        if (now.isReady) finish(now);
      });
      // A newer tap or leaving the screen tree wins over this one.
      if (tap !== doorbellTap.current || lifetime.signal.aborted) return null;
      return doorbellTapRoute(doorbell, {
        isKnownEnvironment: (environmentId) =>
          catalog.isReady && catalog.entries.has(EnvironmentId.make(environmentId)),
      });
    };
    const handleResponse = (response: Notifications.NotificationResponse) =>
      routeAgentNotificationResponseOnce({
        handledResponseIds: handledResponseIds.current,
        response,
        navigate: linkTo,
        resolveBotTarget,
        routeDoorbell,
      });

    const subscription = Notifications.addNotificationResponseReceivedListener((response) => {
      void Promise.resolve()
        .then(() => handleResponse(response))
        .catch((cause) => console.warn("GOAT Bot could not open the alert", cause));
    });
    void consumeLastAgentNotificationResponse({
      getLastResponse: () => Notifications.getLastNotificationResponseAsync(),
      clearLastResponse: () => Notifications.clearLastNotificationResponseAsync(),
      handleResponse,
    });

    return () => {
      lifetime.abort();
      currentTap?.abort();
      subscription.remove();
    };
  }, [linkTo, registry]);
}
