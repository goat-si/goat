// Scoped <ProvidersProvider> bound to a remote machine's provider feed & commands (hostProviderPort(client, machine)).
// Disposed cleanly when the selected remote machine changes or unmounts.
import { useEffect, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "./context.tsx";
import { hostProviderPort, type HostProviderPort } from "./hostProviderPort.ts";

export function RemoteProvidersScope({
  machine,
  children,
}: {
  readonly machine: MachineRef;
  readonly children: ReactNode;
}) {
  const client = useOptionalHostClient();
  const [port, setPort] = useState<HostProviderPort | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- own a remote HostProviderPort per selected machine and dispose on switch/unmount
  useEffect(() => {
    if (!client) {
      setPort(null);
      return;
    }
    const nextPort = hostProviderPort(client, machine);
    setPort(nextPort);
    return () => {
      nextPort.dispose();
    };
  }, [client, machine.nodeId, machine.name]);

  return <ProvidersProvider port={port} machine={machine}>{children}</ProvidersProvider>;
}
