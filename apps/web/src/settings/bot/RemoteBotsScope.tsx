// Settings > Bots & Channels for another machine of the fleet: the machine the page applies to when this home host can
// open that machine's bots there (host_status remoteBots), and that machine's bots, read with list_bots every few seconds
// and again after each change made here. Inside the scope every useClient() command of the page goes to that machine.
import { createContext, useContext, useEffect, useState, type Dispatch, type ReactNode, type SetStateAction } from "react";
import type { BotProfile, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { ScopedClientProvider, useHostContext } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { remoteBotsClient } from "../../host/remoteBotsClient.ts";
import { ScopedProviderEntries } from "../../providers/context.tsx";
import { useMachineProviders } from "../../providers/machineProviders.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import type { SettingsMachineScopeContextValue } from "../settingsScope.tsx";

/** How often another machine's bots are read while its page is open (no bot feed crosses Pen 2). */
const REMOTE_BOTS_INTERVAL_MS = 5000;

export interface RemoteBots {
  readonly machine: MachineRef;
  readonly bots: Readonly<Record<string, BotProfile>>;
  readonly loaded: boolean;
  readonly error: string | null;
}

const RemoteBotsContext = createContext<RemoteBots | null>(null);

/** Another machine's bots when the page is scoped to it; null for this machine. */
export function useRemoteBots(): RemoteBots | null {
  return useContext(RemoteBotsContext);
}

/** The scoped machine is another one (online or not); `openable` when this home host can open its bots now. */
export function useBotsScopeMachine(scopeCtx: SettingsMachineScopeContextValue | null): { readonly machine: MachineRef; readonly openable: boolean } | null {
  const hostCtx = useHostContext();
  const capable = useHostCapability(hostCtx.client, "remoteBots") === true;
  if (scopeCtx?.scope.kind !== "environment" || scopeCtx.scope.isLocal || !scopeCtx.scope.remoteMachine) return null;
  return { machine: scopeCtx.scope.remoteMachine, openable: capable && scopeCtx.scope.online };
}

/** Reads that machine's bots into state; a later read wins and cancel() drops every read still in flight. */
function createRemoteBotsReader(
  hostClient: HostClient,
  machine: MachineRef,
  setState: Dispatch<SetStateAction<Omit<RemoteBots, "machine">>>,
): { readonly read: () => void; readonly cancel: () => void } {
  let seq = 0;
  const read = () => {
    const n = ++seq;
    void hostClient.command({ type: "list_bots", machine }).then(
      (result) => {
        if (n !== seq) return;
        if (result.ok) {
          const bots = result.value?.bots ?? [];
          setState({ bots: Object.fromEntries(bots.map((bot) => [bot.botId, bot])), loaded: true, error: null });
        } else {
          setState((prev) => ({ ...prev, loaded: true, error: result.error?.message ?? null }));
        }
      },
      (reason: unknown) => {
        if (n === seq) setState((prev) => ({ ...prev, loaded: true, error: reason instanceof Error ? reason.message : null }));
      },
    );
  };
  return { read, cancel: () => { seq += 1; } };
}

export function RemoteBotsScope({ machine, children }: { readonly machine: MachineRef; readonly children: ReactNode }) {
  const hostCtx = useHostContext();
  const { nodeId, name } = machine;
  const [state, setState] = useState<Omit<RemoteBots, "machine">>({ bots: {}, loaded: false, error: null });
  const [binding, setBinding] = useState(() => {
    const reader = createRemoteBotsReader(hostCtx.client, machine, setState);
    const client = remoteBotsClient(hostCtx.client, machine, reader.read);
    return { hostClient: hostCtx.client, nodeId, name, reader, client };
  });
  let activeBinding = binding;
  if (binding.hostClient !== hostCtx.client || binding.nodeId !== nodeId || binding.name !== name) {
    const nextMachine: MachineRef = { nodeId, name };
    const reader = createRemoteBotsReader(hostCtx.client, nextMachine, setState);
    const client = remoteBotsClient(hostCtx.client, nextMachine, reader.read);
    activeBinding = { hostClient: hostCtx.client, nodeId, name, reader, client };
    setBinding(activeBinding);
    setState({ bots: {}, loaded: false, error: null });
  }
  const { reader, client } = activeBinding;
  // That machine's bots run on its own providers: every model picker on the page lists them.
  const providers = useMachineProviders(machine);
  // oxlint-disable-next-line goat/react-effect-budget -- reads that machine's bots while its page is open; a later read wins
  useEffect(() => {
    reader.read();
    // PR-059: not while the window is hidden; it reads again when it shows.
    const stopPolling = visibleInterval(reader.read, REMOTE_BOTS_INTERVAL_MS);
    return () => {
      stopPolling();
      reader.cancel();
    };
  }, [reader]);
  return (
    <ScopedClientProvider client={client}>
      <ScopedProviderEntries entries={providers.entries} machine={machine}>
        <RemoteBotsContext.Provider value={{ machine, ...state }}>{children}</RemoteBotsContext.Provider>
      </ScopedProviderEntries>
    </ScopedClientProvider>
  );
}
