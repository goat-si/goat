// Per-machine remote settings and provider feeds live in @goat2/client (Part 3 slice 5C), shared with the phone. This
// module keeps the web import path and binds the shared registry to the web provider sanitizer, i18n and console.
import type { CommandError, MachineRef } from "@goat2/contracts-rs";
import {
  RemoteSettingsFeedRegistry as SharedRemoteSettingsFeedRegistry,
  remoteMachineLabel,
  remoteOutdatedCommandError,
  type RemoteSettingsFeedTransport,
} from "@goat2/client";
import { webT } from "../i18n/index.ts";
import { sanitizeProviderEntries } from "../providers/sanitize.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

export {
  remoteSettingsOutdatedError,
  remoteSettingsOutdatedMessage,
  type RemoteSettingsFeedState,
  type RemoteSettingsFeedStatus,
  type RemoteSettingsFeedTransport,
} from "@goat2/client";

/** This host (the one the window is connected to) cannot run provider steps on another machine yet. */
export function remoteProviderFlowsOutdatedError(machine: MachineRef): CommandError {
  return remoteOutdatedCommandError(webT("providers.port.hostOutdated", { machine: remoteMachineLabel(machine) }));
}

export class RemoteSettingsFeedRegistry extends SharedRemoteSettingsFeedRegistry<ServerProviderEntry> {
  constructor(transport: RemoteSettingsFeedTransport) {
    super(transport, {
      sanitizeProviders: sanitizeProviderEntries,
      onWatcherError: (error) => console.error("Remote host settings watcher failed", error),
    });
  }
}
