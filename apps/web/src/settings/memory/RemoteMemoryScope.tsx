// Settings > Memory for another machine of the fleet: which machine the page applies to when this home host can open that
// machine's memory there (host_status remoteMemory), and the scoped memory client that page uses (one per machine, keyed
// by the caller). Null for this machine, an offline one, or an older home host (the page then keeps its notice).
import { useEffect, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useHostContext } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { RemoteMemoryClient } from "../../host/remoteMemoryClient.ts";
import type { SettingsMachineScopeContextValue } from "../settingsScope.tsx";
import { MemoryRemoteScopeView } from "./MemoryScopedView.tsx";

export function useRemoteMemoryMachine(scopeCtx: SettingsMachineScopeContextValue | null): MachineRef | null {
  const hostCtx = useHostContext();
  const capable = useHostCapability(hostCtx.client, "remoteMemory") === true;
  if (!capable || scopeCtx?.scope.kind !== "environment" || scopeCtx.scope.isLocal || !scopeCtx.scope.online) return null;
  return scopeCtx.scope.remoteMachine;
}

interface RemoteMemoryBinding {
  readonly hostClient: ReturnType<typeof useHostContext>["client"];
  readonly transport: NonNullable<ReturnType<typeof useHostContext>["transport"] | ReturnType<typeof useHostContext>["rawTransport"]>;
  readonly nodeId: string;
  readonly name: string;
  readonly remote: RemoteMemoryClient;
}

export function RemoteMemoryScope({ machine, children }: {
  readonly machine: MachineRef;
  readonly children: (remote: RemoteMemoryClient) => ReactNode;
}) {
  const hostCtx = useHostContext();
  const transport = hostCtx.rawTransport ?? hostCtx.transport ?? null;
  const { nodeId, name } = machine;
  const [binding, setBinding] = useState<RemoteMemoryBinding | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- own the scoped memory client per host/transport/machine and close on switch or unmount
  useEffect(() => {
    if (!transport) {
      setBinding(null);
      return;
    }
    const next = new RemoteMemoryClient(hostCtx.client, transport, { nodeId, name });
    setBinding({ hostClient: hostCtx.client, transport, nodeId, name, remote: next });
    return () => {
      next.close();
    };
  }, [hostCtx.client, transport, nodeId, name]);
  if (!transport) return <MemoryRemoteScopeView />;
  const matches =
    binding !== null &&
    binding.hostClient === hostCtx.client &&
    binding.transport === transport &&
    binding.nodeId === nodeId &&
    binding.name === name;
  return matches ? children(binding.remote) : null;
}
