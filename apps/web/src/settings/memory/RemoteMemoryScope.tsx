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

export function RemoteMemoryScope({ machine, children }: {
  readonly machine: MachineRef;
  readonly children: (remote: RemoteMemoryClient) => ReactNode;
}) {
  const hostCtx = useHostContext();
  const transport = hostCtx.rawTransport ?? hostCtx.transport ?? null;
  const [remote] = useState(() => (transport ? new RemoteMemoryClient(hostCtx.client, transport, machine) : null));
  // oxlint-disable-next-line goat/react-effect-budget -- stop the scoped memory feed's transport listeners when this machine's page closes
  useEffect(() => () => remote?.close(), [remote]);
  return remote ? children(remote) : <MemoryRemoteScopeView />;
}
