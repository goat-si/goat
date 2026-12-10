import { useEffect, useMemo } from "react";
import { AppState } from "react-native";

import { appAtomRegistry } from "../state/atom-registry";
import { environmentPresentations } from "../state/presentation";
import { serverEnvironment } from "../state/server";
import { useAtomCommand } from "../state/use-atom-command";
import { createWidgetRefresher, WIDGET_REFRESH_INTERVAL } from "./subscriptionUsageSnapshot";

export function useSubscriptionUsage(enabled = true) {
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const refresh = useMemo(
    () =>
      createWidgetRefresher(
        (environmentId: Parameters<typeof refreshProviders>[0]["environmentId"]) =>
          refreshProviders({ environmentId, input: { omitProviders: true } }),
      ),
    [refreshProviders],
  );

  useEffect(() => {
    let timer: ReturnType<typeof setInterval> | undefined;
    const update = () => {
      if (!enabled || AppState.currentState !== "active") return;
      const connected = [...appAtomRegistry.get(environmentPresentations.presentationsAtom)]
        .filter(([, presentation]) => presentation.connection.phase === "connected")
        .map(([id]) => id);
      void refresh(connected, Date.now());
    };
    const updateAppState = () => {
      if (timer !== undefined) clearInterval(timer);
      timer = undefined;
      if (!enabled || AppState.currentState !== "active") return;
      update();
      timer = setInterval(update, WIDGET_REFRESH_INTERVAL);
    };
    const unsubscribe = appAtomRegistry.subscribe(
      environmentPresentations.presentationsAtom,
      update,
      { immediate: false },
    );
    const subscription = AppState.addEventListener("change", updateAppState);
    updateAppState();
    return () => {
      unsubscribe();
      subscription.remove();
      clearInterval(timer);
    };
  }, [enabled, refresh]);
}
