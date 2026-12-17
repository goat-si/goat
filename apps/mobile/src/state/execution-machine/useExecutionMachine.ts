import { useAtomValue } from "@effect/atom-react";
import {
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
  return mobileExecutionMachines(primary, environments, snapshots);
}

export function useExecutionMachine() {
  const catalog = useExecutionCatalog();
  const { primary } = catalog;
  const connected = catalog.machines.some((m) => m.environmentId === primary && m.available);
  const call = useAtomCommand(callGoat2NotificationsCommand, { reportFailure: false });
  const [revision, reload] = useState(0);
  // A response belongs to a particular connection and read. Reconnects start pending again.
  const request = useMemo(() => ({ primary, connected, revision }), [primary, connected, revision]);
  const [reading, setReading] = useState<{
    request: typeof request;
    value: Goat2NotificationSettingsReadResult | null;
  }>();
  // oxlint-disable-next-line goat/react-effect-budget -- read this paired host's settings on opening the surface or reconnecting
  useEffect(() => {
    let current = true;
    if (request.primary !== null && request.connected) {
      void call({
        environmentId: request.primary,
        input: { method: GOAT2_NOTIFICATIONS_METHODS.get },
      }).then((result) => {
        if (current)
          setReading({
            request,
            value: AsyncResult.isSuccess(result)
              ? (result.value as Goat2NotificationSettingsReadResult | null)
              : null,
          });
      });
    }
    return () => {
      current = false;
    };
  }, [request, call]);
  const value = reading?.request === request ? reading.value : undefined;
  const settings = value?.ok ? value : undefined;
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
    setReading((previous) =>
      previous?.request === request
        ? {
            request,
            value: { ...settings, defaultExecutionMachine: answer.defaultExecutionMachine },
          }
        : previous,
    );
    return true;
  }
  return {
    ...catalog,
    ...resolved,
    settings,
    save,
    failed: value !== undefined && !settings,
    retry: () => reload((n) => n + 1),
  };
}
