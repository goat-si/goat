// The Home machine's own settings for the Standby backup section, as a store React can subscribe to without an effect.
import type { HostSettings, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";

export type HomeSettings = { readonly status: "loading" | "live" | "unavailable"; readonly settings: HostSettings | null };

export interface HomeSettingsStore {
  readonly read: () => HomeSettings;
  readonly subscribe: (onChange: () => void) => () => void;
}

const LOADING: HomeSettings = { status: "loading", settings: null };
const UNAVAILABLE: HomeSettings = { status: "unavailable", settings: null };

/** machine null reads the host this app is connected to. */
export function homeSettingsStore(client: HostClient | null, machine: MachineRef | null): HomeSettingsStore {
  let now = client === null ? UNAVAILABLE : LOADING;
  return {
    read: () => now,
    subscribe: (onChange) => {
      if (client === null) return () => {};
      const show = (next: HomeSettings) => {
        now = next;
        onChange();
      };
      if (machine === null) {
        return client.watchSettings((settings) => show(settings === null ? LOADING : { status: "live", settings }));
      }
      return client.watchMachineSettings(machine, (state) => {
        if (state.status === "live" && state.settings !== null) show({ status: "live", settings: state.settings });
        else show(state.status === "refused" || state.status === "disconnected" ? UNAVAILABLE : LOADING);
      });
    },
  };
}
