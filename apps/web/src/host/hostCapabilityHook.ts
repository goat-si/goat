// A host_status capability flag by name (goat2_p7_bot_screens: botWorkLedger, botStallAlerts), read without an effect:
// one shared watch per client and flag while any component reads it (@goat2/client createClientWatch). null before
// the host answers, so a screen that needs the flag shows nothing until then.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "./client.ts";
import type { HostCapabilityField } from "./computerUsePermissions.ts";

type Watchable = Pick<HostClient, "watchHostCapability"> & Partial<Pick<HostClient, "watchHostStatus">>;
type Field = HostCapabilityField | "executionMachineDefaults";

const watch = createClientWatch<Field, boolean | null>();

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchHostCapability === "function";

function subscribe(client: Watchable | null | undefined, field: Field, onChange: () => void): () => void {
  if (!watchable(client)) return () => {};
  if (field === "executionMachineDefaults") {
    return watch.subscribe(client, field, emit => client.watchHostStatus?.(status =>
      emit(status === null ? null : status.executionMachineDefaults === true)) ?? (() => {}), onChange);
  }
  return watch.subscribe(client, field, (emit) => client.watchHostCapability(field, emit), onChange);
}

/** true: the host advertises the flag; false: it does not; null: not known yet. */
export function useHostCapability(client: Watchable | null | undefined, field: Field): boolean | null {
  return useSyncExternalStore(
    (onChange) => subscribe(client, field, onChange),
    () => (watchable(client) ? watch.read(client, field) : null),
    () => null,
  );
}

