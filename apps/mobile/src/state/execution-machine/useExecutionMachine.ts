import { useAtomValue } from "@effect/atom-react";
import {
  type MobileExecutionSettings,
  getMobileExecutionSettings,
  getMobileFleetSnapshots,
  subscribeMobileFleetSnapshots,
} from "@goat2/client/fleet-interest";
import {
  GOAT2_NOTIFICATIONS_METHODS,
  type Goat2NotificationSettingsReadResult,
  type Goat2NotificationSettingsUpdateResult,
} from "@goat2/client/notifications";
import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useEnvironments } from "../environments";
import { mobileGoatBotHomeEnvironmentIdAtom } from "../goatBotHomeEnvironment";
import {
  lastExecutionMachine,
  subscribeLastExecutionMachine,
} from "../lastExecutionMachine";
import { useAtomCommand } from "../use-atom-command";
import { callGoat2NotificationsCommand } from "../hostNotificationSettingsReader";
import { mobileExecutionMachines, resolveMobileMachine } from "./mobileExecutionMachine";

export function useExecutionCatalog(destination?: EnvironmentId) {
  const { environments } = useEnvironments();
  const home = useAtomValue(mobileGoatBotHomeEnvironmentIdAtom);
  const connected = environments.filter((e) => e.connection.phase === "connected");
  const primary =
    destination ??
    connected.find((e) => e.environmentId === home)?.environmentId ??
    connected[0]?.environmentId ??
    environments.find((e) => e.environmentId === home)?.environmentId ??
    environments[0]?.environmentId ??
    null;
  const snapshots = useSyncExternalStore(subscribeMobileFleetSnapshots, getMobileFleetSnapshots);
  return {
    ...mobileExecutionMachines(primary, environments, snapshots),
    isFleetCurrent: () => snapshots === getMobileFleetSnapshots(),
  };
}

export function useExecutionMachine() {
  const catalog = useExecutionCatalog();
  const { primary } = catalog;
  const connected = catalog.machines.some((m) => m.environmentId === primary && m.available);
  const call = useAtomCommand(callGoat2NotificationsCommand, { reportFailure: false });
  const live = useSyncExternalStore(subscribeMobileFleetSnapshots, () => getMobileExecutionSettings(primary));
  const [retry, reload] = useState<{ live: typeof live }>();
  // A response belongs to a particular connection and read. Reconnects start pending again.
  const request = useMemo(
    () => ({ primary, connected, retry, live }),
    [primary, connected, retry, live],
  );
  const [reading, setReading] = useState<{
    request: typeof request;
    value: MobileExecutionSettings | null;
  }>();
  // oxlint-disable-next-line goat/react-effect-budget -- read this paired host's settings on opening the surface or reconnecting
  useEffect(() => {
    let current = true;
    // Most screens open after the live settings subscription has answered. Bound the
    // initial wait with the normal settings command and discard it on any live update.
    if (!request.primary || !request.connected || !request.live) return;
    const retrying = request.retry?.live === request.live && request.live.value?.executionMachineReadFailed;
    if (!request.live.value || retrying) {
      void call({
        environmentId: request.primary,
        input: { method: GOAT2_NOTIFICATIONS_METHODS.get },
      }).then((result) => {
        if (!current) return;
        const answer = AsyncResult.isSuccess(result)
          ? (result.value as Goat2NotificationSettingsReadResult | null)
          : null;
        setReading({ request, value: answer?.ok ? answer : null });
      });
    }
    return () => {
      current = false;
    };
  }, [request, call]);
  const value = reading?.request === request ? reading.value : connected ? live?.value : undefined;
  const settings = value && !value.executionMachineReadFailed ? value : undefined;
  const lastUsed = useSyncExternalStore(subscribeLastExecutionMachine, () =>
    lastExecutionMachine(primary),
  );
  const resolved = resolveMobileMachine(
    catalog,
    settings?.defaultExecutionMachine,
    settings !== undefined,
    lastUsed,
  );
  async function save(setting: string) {
    if (!primary || !settings?.canWrite || settings.defaultExecutionMachine === undefined)
      return false;
    const result = await call({
      environmentId: primary,
      input: {
        method: GOAT2_NOTIFICATIONS_METHODS.update,
        payload: { defaultExecutionMachine: setting },
      },
    });
    const answer = AsyncResult.isSuccess(result)
      ? (result.value as Goat2NotificationSettingsUpdateResult | null)
      : null;
    // The runtime returns the value from the destination's settings frame, after the command.
    if (!answer?.ok || answer.defaultExecutionMachine !== setting) return false;
    setReading({ request, value: { ...settings, defaultExecutionMachine: setting } });
    return true;
  }
  return {
    ...catalog,
    ...resolved,
    settings,
    save,
    // The roster can quick-create in the same tick as a settings or fleet push, before React renders.
    isCurrent: () =>
      getMobileExecutionSettings(primary) === live &&
      catalog.isFleetCurrent() &&
      lastExecutionMachine(primary) === lastUsed,
    failed: value !== undefined && !settings,
    retry: () => reload({ live }),
  };
}
