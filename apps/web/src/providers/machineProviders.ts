// The provider list of the machine a remote thread runs on. A remote thread's model chip must read its own machine's
// catalog: the local one can lack the model or describe it differently (another default speed tier, other reasoning
// steps), and v1 always read the thread's environment (one connection per machine, packages/client-runtime/src/
// connection/catalogHost.ts:36 @916b5ccc1b2). The list comes from get_machine_new_thread_options, the peer RPC the
// new-thread machine picker already uses (NewThreadMachinePicker.tsx).
import { useEffect, useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { ServerProviderEntry } from "./wire.ts";
import { sanitizeProviderEntries } from "./sanitize.ts";
import { webT } from "../i18n/index.ts";

export interface MachineProviders {
  /** The machine's providers, or null while they load, when they could not be read, or without a machine. */
  readonly entries: ServerProviderEntry[] | null;
  readonly error: string | null;
}

const NONE: MachineProviders = { entries: null, error: null };
/** A machine whose list could not be read (offline, unreachable) is asked again this often while it is shown. */
export const MACHINE_PROVIDERS_RETRY_MS = 15_000;

export function useMachineProviders(machine: MachineRef | null | undefined): MachineProviders {
  const client = useClient();
  // A reply lost to a dropped connection (or a refusal) is read again once the host connection is back.
  const connected = useHostSelector((snapshot) => snapshot.connection === "open", Object.is);
  const nodeId = machine?.nodeId ?? null;
  const [held, setHeld] = useState<{ client: unknown; nodeId: string; value: MachineProviders } | null>(null);
  // ratchet-allow react-effect-hooks -- loads the remote machine's catalog over a peer RPC and drops a stale reply
  useEffect(() => {
    if (!machine || !connected) return;
    let active = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    // A failed read keeps its reason shown and is read again, so a machine that comes back unlocks what it locked.
    const done = (value: MachineProviders) => {
      if (!active) return;
      setHeld({ client, nodeId: machine.nodeId, value });
      if (value.error !== null) retry = setTimeout(read, MACHINE_PROVIDERS_RETRY_MS);
    };
    const read = () => {
      client.command({ type: "get_machine_new_thread_options", machine }).then((result) => {
        const providers = result.ok ? result.value?.machineNewThreadOptions?.providers : undefined;
        done(providers ? { entries: sanitizeProviderEntries(providers), error: null } : { entries: null, error: result.error?.message ?? webT("providers.machineModelsFailed") });
      }, (reason: unknown) => done({ entries: null, error: reason instanceof Error ? reason.message : webT("providers.machineModelsFailed") }));
    };
    read();
    return () => { active = false; clearTimeout(retry); };
  }, [client, nodeId, connected]);
  return held && held.client === client && held.nodeId === nodeId ? held.value : NONE;
}

/** The provider entry a chat runs on: from its own machine's list, never this machine's entry of the same id. */
export function useThreadProvider(machine: MachineRef | null | undefined, instanceId: string, local: ServerProviderEntry | null): ServerProviderEntry | null {
  const remote = useMachineProviders(machine);
  return machine ? remote.entries?.find((entry) => entry.instanceId === instanceId) ?? null : local;
}
