import { resolveBotAttentionDecision } from "@goat2/client-runtime/goatBot";
import { serverEnvironment } from "../../state/server";
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId } from "@goat2/contracts";
import { type ChannelAttentionTarget } from "@goat2/contracts/channel-bot-attention";
import { channelEnvironment } from "../../state/channels";
import { environmentCatalog } from "../../connection/catalog";
import { connectedEnvironmentIdsAtom, environmentPresentations } from "../../state/presentation";
import { AsyncResult, Atom } from "effect/reactivity";
import { resolveMobileBotAttentionLink } from "./goatBotAttentionLink";
import { startMobileBotAttention } from "./goatBotLocalAlerts";
import { useContext, useEffect, useLayoutEffect, useRef } from "react";
import * as Notifications from "expo-notifications";
import { mobilePreferencesAtom } from "../../state/preferences";
import { loadedMobileGoatBotSelection } from "../goat-bot/goatBotHomeMode";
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
import { currentLiveCall, subscribeLiveCall } from "../../state/liveCall";
import { buildMobilePresencePayload, sendMobileClientPresenceCommand } from "./mobilePresence";
import { startMobileNotificationDismissSync } from "./mobileNotificationDismissRuntime";
import { startLocalAgentActivityLazily } from "./localAgentActivityRuntime";
import { routeAgentNotificationResponseOnce, threadDeepLinkOnScreen } from "./notificationPayload";
import { subscribeToAgentNotificationResponses } from "./notificationResponseConsumer";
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

// A tap routes once it knows the paired machines and which GOAT Bot conversation the bot chat shows.
const doorbellTapReadyAtom = Atom.make(
  (get) =>
    get(environmentCatalog.catalogValueAtom).isReady && !AsyncResult.isInitial(get(mobilePreferencesAtom)),
);

// Loaded on first use so the Live Activity and Watch modules stay out of the startup graph.
const loadLocalAgentActivity = () =>
  import("./localAgentActivityApp").then((module) => module.startAppLocalAgentActivity);

export function useAgentNotificationNavigation(
  pathname: string,
  navigationState: NavigationState,
): void {
  const registry = useContext(RegistryContext);
  const sendPresence = useAtomCommand(sendMobileClientPresenceCommand, { reportFailure: false });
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

  const lastSentPresenceRef = useRef<Map<EnvironmentId, string>>(new Map());
  const inFlightPresenceRef = useRef<Map<EnvironmentId, string>>(new Map());
  const presenceAttemptGenRef = useRef<Map<EnvironmentId, number>>(new Map());
  const emitPresenceRef = useRef<((appActive: boolean) => void) | null>(null);

  useEffect(() => {
    const emitPresence = (appActive: boolean) => {
      const onInboxScreen =
        routeKindRef.current === "decisions" ||
        (routeKindRef.current === "home" && isHomeInboxTabActive());
      const catalog = registry.get(environmentCatalog.catalogValueAtom);
      if (!catalog.isReady) return;
      const live = currentLiveCall();
      const liveEnvironmentId =
        live?.confirmed && !live.muted ? live.target.environmentId : undefined;
      const currentThread = threadOnScreenWith(deepLinkOnScreen.current);
      const lastSent = lastSentPresenceRef.current;
      const inFlight = inFlightPresenceRef.current;
      const attemptGen = presenceAttemptGenRef.current;
      for (const environmentId of lastSent.keys()) {
        if (!catalog.entries.has(environmentId)) {
          lastSent.delete(environmentId);
          inFlight.delete(environmentId);
          attemptGen.delete(environmentId);
        }
      }
      for (const environmentId of catalog.entries.keys()) {
        const phase = registry.get(
          environmentPresentations.presentationAtom(environmentId),
        )?.connection.phase;
        if (phase !== "connected") {
          lastSent.delete(environmentId);
          inFlight.delete(environmentId);
          attemptGen.set(environmentId, (attemptGen.get(environmentId) ?? 0) + 1);
          continue;
        }
        const payload = buildMobilePresencePayload({
          liveEnvironmentId,
          environmentId,
          appActive,
          threadOnScreen: currentThread,
          onInboxScreen,
        });
        const key = `${payload.focused ? "1" : "0"}\0${payload.activeThreadIds.join(",")}\0${payload.viewingInbox ? "1" : "0"}\0${payload.voiceActive ? "1" : "0"}`;
        if (lastSent.get(environmentId) === key || inFlight.get(environmentId) === key) continue;
        // Clear lastSent immediately before sending a new key so an A -> B (in-flight) -> A
        // transition does not suppress the return to A.
        lastSent.delete(environmentId);
        const gen = (attemptGen.get(environmentId) ?? 0) + 1;
        attemptGen.set(environmentId, gen);
        inFlight.set(environmentId, key);
        void sendPresence({ environmentId, input: payload }).then((result) => {
          if (attemptGen.get(environmentId) !== gen) return;
          if (inFlight.get(environmentId) === key) inFlight.delete(environmentId);
          if (AsyncResult.isSuccess(result) && result.value !== null) {
            lastSent.set(environmentId, key);
          }
        });
      }
    };
    emitPresenceRef.current = emitPresence;
    emitPresence(AppState.currentState === "active");
    const unsubscribeConnected = registry.subscribe(
      connectedEnvironmentIdsAtom,
      (connectedIds) => {
        const connectedSet = new Set(connectedIds);
        const lastSent = lastSentPresenceRef.current;
        const inFlight = inFlightPresenceRef.current;
        const attemptGen = presenceAttemptGenRef.current;
        for (const environmentId of [...lastSent.keys(), ...inFlight.keys()]) {
          if (!connectedSet.has(environmentId)) {
            lastSent.delete(environmentId);
            inFlight.delete(environmentId);
            attemptGen.set(environmentId, (attemptGen.get(environmentId) ?? 0) + 1);
          }
        }
        emitPresence(AppState.currentState === "active");
      },
      { immediate: false },
    );
    const appStateSub = AppState.addEventListener("change", (nextState) => {
      emitPresence(nextState === "active");
    });
    // Opening or leaving a bot conversation changes the thread in front without a route change.
    const stopVoice = subscribeLiveCall(() => emitPresence(AppState.currentState === "active"));
    const stopBotChat = subscribeBotChatOnScreen(() => {
      setAndroidThreadOnScreen(threadOnScreenWith(deepLinkOnScreen.current));
      emitPresence(AppState.currentState === "active");
    });
    Notifications.setNotificationHandler({
      handleNotification: (notification) => {
        // In the app no alert drops over the screen; out of it, alerts show (foregroundNotificationBehavior.ts).
        const behavior = foregroundNotificationBehavior(
          notification,
          AppState.currentState === "active",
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
      emitPresenceRef.current = null;
      unsubscribeConnected();
      appStateSub.remove();
      stopVoice();
      stopBotChat();
      Notifications.setNotificationHandler(null);
    };
  }, [registry, sendPresence]);

  useEffect(() => {
    emitPresenceRef.current?.(AppState.currentState === "active");
  }, [pathname, navigationState]);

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
      startMobileNotificationDismissSync(registry, () => {
        const live = currentLiveCall();
        return {
          threadOnScreen: threadOnScreenWith(deepLinkOnScreen.current),
          onInboxScreen:
            routeKindRef.current === "decisions" ||
            (routeKindRef.current === "home" && isHomeInboxTabActive()),
          liveEnvironmentId:
            live?.confirmed && !live.muted ? live.target.environmentId : undefined,
        };
      }),
    [registry],
  );

  // oxlint-disable-next-line goat/react-effect-budget -- Keep one native alert reader per connected environment.
  useEffect(() => startMobileBotAttention(registry, () => localeRef.current), [registry]);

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
    const tapRoute = (doorbell: Doorbell) => {
      const catalog = readCatalog();
      const botRef = loadedMobileGoatBotSelection(registry.get(mobilePreferencesAtom))?.botRef ?? null;
      return doorbellTapRoute(doorbell, {
        isKnownEnvironment: (environmentId) =>
          catalog.isReady && catalog.entries.has(EnvironmentId.make(environmentId)),
        botChat: botRef,
      });
    };
    const routeDoorbell = async (doorbell: Doorbell) => {
      doorbellTap.current += 1;
      const tap = doorbellTap.current;
      // A tap while the app is warm opens its conversation at once.
      if (registry.get(doorbellTapReadyAtom)) return tapRoute(doorbell);
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => finish(), DOORBELL_CATALOG_WAIT_MS);
        let unsubscribe: (() => void) | undefined;
        let done = false;
        function finish() {
          if (done) return;
          done = true;
          clearTimeout(timer);
          unsubscribe?.();
          lifetime.signal.removeEventListener("abort", onAbort);
          resolve();
        }
        function onAbort() {
          finish();
        }
        lifetime.signal.addEventListener("abort", onAbort, { once: true });
        unsubscribe = registry.subscribe(doorbellTapReadyAtom, (ready) => {
          if (ready) finish();
        });
        if (registry.get(doorbellTapReadyAtom)) finish();
      });
      // A newer tap or leaving the screen tree wins over this one.
      if (tap !== doorbellTap.current || lifetime.signal.aborted) return null;
      return tapRoute(doorbell);
    };
    const handleResponse = (response: Notifications.NotificationResponse) =>
      routeAgentNotificationResponseOnce({
        handledResponseIds: handledResponseIds.current,
        response,
        navigate: linkTo,
        resolveBotTarget,
        routeDoorbell,
      });

    const stopResponses = subscribeToAgentNotificationResponses({
      getLastResponse: () => Notifications.getLastNotificationResponseAsync(),
      clearLastResponse: () => Notifications.clearLastNotificationResponseAsync(),
      handleResponse,
      subscribeToResponses: Notifications.addNotificationResponseReceivedListener,
      // Dismissing the Android shade can restore window focus without an AppState change.
      ...(Platform.OS === "android"
        ? { subscribeToFocus: (listener) => AppState.addEventListener("focus", listener) }
        : {}),
    });

    return () => {
      lifetime.abort();
      currentTap?.abort();
      stopResponses();
    };
  }, [linkTo, registry]);
}
