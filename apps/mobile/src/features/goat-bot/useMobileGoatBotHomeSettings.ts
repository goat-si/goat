import {
  planGoatBotHomeChange,
  writeGoatBotHomeChange,
  pickGoatBotHomeMoveTarget,
} from "@goat2/client-runtime/goatBot/home";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { resolveGoatBotHomeSelection } from "@goat2/client-runtime/goatBot";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import { AuthSettingsWriteScope, type EnvironmentId, type GoatBotHomeClaim } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useMemo, useRef, useState } from "react";

import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry } from "../../state/atom-registry";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { serverEnvironment } from "../../state/server";
import { readEnvironmentScope, useEnvironmentsWithScope } from "../../state/session";
import {
  mobileGoatBotSelection,
  pickMobileGoatBotEnvironment,
  pickMobileGoatBotFailoverTarget,
} from "./goatBotHomeMode";
import { useMobileGoatBotEnvironments } from "./useMobileGoatBotEnvironments";

/** Reading home never starts synchronization; only the mounted worker does. */
export function useMobileGoatBotHomeSettings() {
  const environments = useMobileGoatBotEnvironments();
  const preferences = useAtomValue(mobilePreferencesAtom);
  const preferencesLoaded = AsyncResult.isSuccess(preferences);
  const { botRef, pickedEnvironmentId } = useMemo(
    () =>
      AsyncResult.isSuccess(preferences)
        ? mobileGoatBotSelection(preferences.value)
        : { botRef: null, pickedEnvironmentId: null },
    [preferences],
  );
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  const home = useMemo(
    () => resolveGoatBotHomeSelection(environments, botRef),
    [environments, botRef],
  );
  const writableIds = useEnvironmentsWithScope(environments, AuthSettingsWriteScope);
  const write = useCallback(
    async (environmentId: EnvironmentId, claim: GoatBotHomeClaim) => {
      const target = home.targets.find((entry) => entry.environmentId === environmentId);
      if (
        !target?.connected ||
        !target.supportsHome ||
        !readEnvironmentScope(environmentId, AuthSettingsWriteScope)
      )
        return false;
      try {
        const result = await runAtomCommand(appAtomRegistry, serverEnvironment.updateSettings, {
          environmentId,
          input: { patch: { goatBotHome: claim } },
        });
        return result._tag === "Success";
      } catch {
        return false;
      }
    },
    [home.targets],
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const observedMax = useRef<GoatBotHomeClaim | null>(null);
  const moveTargetId = pickGoatBotHomeMoveTarget({
    targets: home.targets,
    writableIds,
    primaryEnvironmentId: environments.find((entry) => entry.primary)?.environmentId ?? null,
  });
  const moveTarget =
    moveTargetId === null
      ? null
      : {
          environmentId: moveTargetId,
          label:
            environments.find((entry) => entry.environmentId === moveTargetId)?.label ??
            moveTargetId.slice(0, 8),
        };
  // Machines without Home claims (GOAT 2 hosts) keep the bot on its own computer; when that one is
  // offline, the person can move this device's bot to a connected one. Claims move with changeHome.
  const botComputerId = home.supported
    ? null
    : (pickMobileGoatBotEnvironment(environments, botRef, pickedEnvironmentId)?.environmentId ??
      botRef?.environmentId ??
      pickedEnvironmentId);
  // No host advertises a Pool active brain yet; pickMobileGoatBotFailoverTarget prefers one when it does.
  const failoverEnvironment = pickMobileGoatBotFailoverTarget(environments, botComputerId);
  const failoverTarget =
    failoverEnvironment === null
      ? null
      : {
          environmentId: failoverEnvironment.environmentId,
          label: failoverEnvironment.label ?? failoverEnvironment.environmentId.slice(0, 8),
        };
  /** One tap from an offline computer: this device's bot answers on that computer from now on. */
  function switchBotComputer(environmentId: EnvironmentId) {
    if (!preferencesLoaded || home.supported) return;
    savePreferences({ goatBotEnvironmentId: environmentId });
  }
  function changeHome(environmentId: EnvironmentId) {
    if (busy || home.resolution.state === "unknown") return;
    const change = planGoatBotHomeChange({
      environmentId,
      targets: home.targets,
      writableIds,
      currentClaim: home.resolution.state === "claimed" ? home.resolution.claim : null,
      observedMax: observedMax.current,
      now: Date.now(),
      randomId: uuidv4,
    });
    if (change === null) return;
    observedMax.current = change.claim;
    setBusy(true);
    setError(null);
    void writeGoatBotHomeChange(change, write)
      .then((success) => {
        if (!success) setError("Could not save on every computer. Reconnect to sync the choice.");
      })
      .finally(() => setBusy(false));
  }
  return {
    busy,
    error,
    changeHome,
    moveTarget,
    failoverTarget,
    switchBotComputer,
    ...home,
    /** The bot this device saved, which picks the machine where no Home claims exist. */
    botRef,
    pickedEnvironmentId,
    preferencesLoaded,
    environments,
    writableIds,
    write,
  };
}
