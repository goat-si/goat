import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import { mobilePoolRoute, subscribePoolOwners, poolOwnerSnapshot } from "./mobilePoolOwner";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import {
  StackActions,
  useNavigation,
  useNavigationState,
  type NavigationProp,
  type ParamListBase,
} from "@react-navigation/native";
import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";

import { resolveGoatBotHomeSelection } from "@goat2/client-runtime/goatBot";
import { useKeptBotSummary } from "./useOfflineBotSummary";
import { useMobileGoatBotEnvironments } from "./useMobileGoatBotEnvironments";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import {
  effectiveHomeMode,
  mobileBotSource,
  loadedMobileGoatBotSelection,
  mobileGoatBotKnown,
  mobileGoatBotDetailOpen,
} from "./goatBotHomeMode";

let advertised: ReadonlySet<EnvironmentId> = new Set();
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const snapshot = () => advertised;

function usePoolRoute(
  environments: ReturnType<typeof useMobileGoatBotEnvironments>,
  source: ReturnType<typeof mobileBotSource>,
) {
  const owners = useSyncExternalStore(subscribePoolOwners, poolOwnerSnapshot, poolOwnerSnapshot);
  return useMemo(() => mobilePoolRoute(environments, source, owners), [environments, source, owners]);
}

/** Connection loss does not erase a capability already advertised in this app session. */
export function useMobileGoatBotHomeMode() {
  const result = useAtomValue(mobilePreferencesAtom);
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  const environments = useMobileGoatBotEnvironments();
  const advertisedEnvironments = useSyncExternalStore(subscribe, snapshot, snapshot);
  useEffect(() => {
    const next = new Set(advertised);
    for (const environment of environments) {
      if (environment.supportsChannelLedger && !advertised.has(environment.environmentId)) {
        next.add(environment.environmentId);
      }
    }
    if (next.size !== advertised.size) {
      advertised = next;
      for (const listener of listeners) listener();
    }
  }, [environments]);
  const selection = loadedMobileGoatBotSelection(result);
  const loaded = selection !== undefined;
  const prefsLoading = AsyncResult.isInitial(result);
  const preferences = AsyncResult.isSuccess(result) ? result.value : null;
  const botRef = selection?.botRef ?? null;
  const pickedEnvironmentId = selection?.pickedEnvironmentId ?? null;
  const account = useAtomValue(managedRelaySessionAtom)?.accountId ?? null;
  const source = mobileBotSource(environments, botRef, pickedEnvironmentId);
  const poolRoute = usePoolRoute(environments, source);
  const home = resolveGoatBotHomeSelection(environments, botRef);
  const known =
    mobileGoatBotKnown(
      environments,
      botRef,
      home.resolution.state === "claimed" ? home.resolution.claim : null,
    ) ||
    pickedEnvironmentId !== null ||
    advertisedEnvironments.size > 0;
  const mode = effectiveHomeMode(preferences?.homeMode, known);
  const setMode = useCallback(
    (homeMode: "thread" | "bot") => {
      if (loaded) savePreferences({ homeMode });
    },
    [loaded, savePreferences],
  );
  return {
    mode, known, loaded, prefsLoading, account, poolRoute,
    botRef: poolRoute === undefined ? botRef : null,
    pickedEnvironmentId: poolRoute === undefined ? pickedEnvironmentId : source?.environmentId ?? null,
    environments, home, setMode,
  };
}

export function useMobileGoatBotModeWithOfflineSummary(restoreOffline = true) {
  const home = useMobileGoatBotHomeMode();
  const preferences = useAtomValue(mobilePreferencesAtom);
  // A paired computer can connect before its first capability advertisement. Keep
  // the sidebar in the saved mode while its verified local summary is still usable.
  const only = home.environments.length === 1 ? home.environments[0] : undefined;
  const summary = useKeptBotSummary(
    only?.environmentId ?? null,
    restoreOffline && !home.known && only?.homeTarget?.settingsLoaded !== true,
    only !== undefined,
  );
  if (summary == null) return home;
  return {
    ...home,
    known: true,
    mode: effectiveHomeMode(
      AsyncResult.isSuccess(preferences) ? preferences.value.homeMode : undefined,
      true,
    ),
  };
}

/** Both the compact header and the persistent sidebar return to empty detail. */
export function useMobileGoatBotModeButton() {
  const home = useMobileGoatBotModeWithOfflineSummary();
  const { mode, setMode } = home;
  const navigation = useNavigation<NavigationProp<ParamListBase>>();
  const threadOpen = useNavigationState(mobileGoatBotDetailOpen);
  const toggle = useCallback(() => {
    const state = navigation.getState();
    const threadOpen = mobileGoatBotDetailOpen(state);
    const homeMode = threadOpen || mode !== "bot" ? "bot" : "thread";
    setMode(homeMode);
    if (homeMode === "bot") {
      if (state.routes.some((route) => route.name === "Home"))
        navigation.dispatch(StackActions.popTo("Home"));
      else navigation.dispatch(StackActions.replace("Home"));
    }
  }, [mode, setMode, navigation]);
  return { ...home, threadOpen, toggle };
}

export { mainBotChat } from "./mobilePoolOwner";
