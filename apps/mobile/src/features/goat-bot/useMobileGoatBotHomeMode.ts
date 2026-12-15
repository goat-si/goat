import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import { mobilePoolRoute, subscribePoolOwners, poolOwnerSnapshot, poolReadingsCurrent } from "./mobilePoolOwner";
import { RegistryContext, useAtomSet, useAtomValue } from "@effect/atom-react";
import {
  StackActions,
  useNavigation,
  useNavigationState,
  type NavigationProp,
  type ParamListBase,
} from "@react-navigation/native";
import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useContext, useEffect, useMemo, useSyncExternalStore } from "react";

import { resolveGoatBotHomeSelection } from "@goat2/client-runtime/goatBot";
import { useKeptBotSummary } from "./useOfflineBotSummary";
import { useMobileGoatBotEnvironments } from "./useMobileGoatBotEnvironments";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import {
  effectiveHomeMode,
  loadedMobileGoatBotSelection,
  mobileGoatBotKnown,
  mobileGoatBotDetailOpen,
  pickMobileGoatBotEnvironment,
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
  source: ReturnType<typeof pickMobileGoatBotEnvironment>,
) {
  const owners = useSyncExternalStore(subscribePoolOwners, poolOwnerSnapshot, poolOwnerSnapshot);
  const sourceId = source?.environmentId ?? null;
  const sourceReading = sourceId === null ? undefined : owners.get(sourceId);
  const targetNodeId = sourceReading?.value ? sourceReading.value.owner.nodeId : null;
  const target =
    targetNodeId === null
      ? undefined
      : environments.find((entry) => entry.environmentId === targetNodeId);
  const targetId = target?.environmentId ?? null;
  const targetReading = targetId === null ? undefined : owners.get(targetId);
  const sourceConnected = source?.connected === true;
  const sourceRefused = source?.refused === true;
  const sourceSupportsLedger = source?.supportsChannelLedger === true;
  const targetConnected = target?.connected === true;
  const targetRefused = target?.refused === true;
  const targetSupportsLedger = target?.supportsChannelLedger === true;
  return useMemo(() => {
    if (sourceId === null) return { poolRoute: undefined, isRouteCurrent: () => true };
    const sourceEntry = {
      environmentId: sourceId,
      connected: sourceConnected,
      refused: sourceRefused,
      supportsChannelLedger: sourceSupportsLedger,
      primary: false,
    };
    const entries =
      targetId !== null && targetId !== sourceId
        ? [
            sourceEntry,
            {
              environmentId: targetId,
              connected: targetConnected,
              refused: targetRefused,
              supportsChannelLedger: targetSupportsLedger,
              primary: false,
            },
          ]
        : [sourceEntry];
    const scopedOwners = new Map<string, NonNullable<typeof sourceReading>>();
    if (sourceReading !== undefined) scopedOwners.set(sourceId, sourceReading);
    if (targetId !== null && targetId !== sourceId && targetReading !== undefined) {
      scopedOwners.set(targetId, targetReading);
    }
    return {
      poolRoute: mobilePoolRoute(entries, sourceEntry, scopedOwners),
      refusedId: targetRefused ? targetId : sourceRefused ? sourceId : null,
      isRouteCurrent: () => poolReadingsCurrent(scopedOwners, sourceId, targetId),
    };
  }, [
    sourceId,
    sourceConnected,
    sourceRefused,
    sourceSupportsLedger,
    sourceReading,
    targetId,
    targetConnected,
    targetRefused,
    targetSupportsLedger,
    targetReading,
  ]);
}

/** Connection loss does not erase a capability already advertised in this app session. */
export function useMobileGoatBotHomeMode() {
  const registry = useContext(RegistryContext);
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
  const home = useMemo(
    () => resolveGoatBotHomeSelection(environments, botRef),
    [environments, botRef],
  );
  const source = useMemo(() => {
    if (home.supported) {
      const targetId =
        home.resolution.state === "claimed" ? home.resolution.claim.environmentId : home.candidateId;
      return environments.find((entry) => entry.environmentId === targetId) ?? null;
    }
    return pickMobileGoatBotEnvironment(environments, botRef, pickedEnvironmentId);
  }, [environments, home, botRef, pickedEnvironmentId]);
  const { poolRoute, refusedId, isRouteCurrent } = usePoolRoute(environments, source);
  const savedId = botRef?.environmentId;
  const savedThread = botRef?.threadId;
  // A press may arrive after preferences or an applied connection changed but before
  // React committed the replacement. Compare the original selection even in Pool mode.
  const isHomeCurrent = useCallback(() => {
    const current = loadedMobileGoatBotSelection(registry.get(mobilePreferencesAtom));
    return isRouteCurrent() && current !== undefined &&
      current.pickedEnvironmentId === pickedEnvironmentId &&
      current.botRef?.environmentId === savedId && current.botRef?.threadId === savedThread &&
      (registry.get(managedRelaySessionAtom)?.accountId ?? null) === account;
  }, [registry, isRouteCurrent, pickedEnvironmentId, savedId, savedThread, account]);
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
    mode, known, loaded, prefsLoading, account, poolRoute, source, refusedId, isHomeCurrent,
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
