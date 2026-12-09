// Add a machine entry points (Fleet header, Settings › Machines): shown only while the host advertises
// host_status.sshConnect (PART1 split-feature switch), opening the AddMachineDialog against this host.
import { useState, useSyncExternalStore, type ReactNode } from "react";
import type { FleetMachine } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { tailscaleOffKey } from "../identity/tailscaleReach.ts";
import { AddMachineDialog, type AddMachineFleet, type AddMachinePort } from "./AddMachineDialog.tsx";
import { machineOnline } from "./machineState.ts";

type CapabilityStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => boolean };
type Capability = "sshConnect" | "tailnetPeers";
const stores = new WeakMap<HostClient, Partial<Record<Capability, CapabilityStore>>>();

function capabilityStore(client: HostClient, field: Capability): CapabilityStore {
  const byField = stores.get(client) ?? {};
  stores.set(client, byField);
  let store = byField[field];
  if (!store) {
    let enabled = false;
    const watch = field === "sshConnect" ? client.watchSshConnectCapability.bind(client) : client.watchTailnetPeersCapability.bind(client);
    store = {
      subscribe: (cb) =>
        watch((value) => {
          enabled = value === true;
          cb();
        }),
      get: () => enabled,
    };
    byField[field] = store;
  }
  return store;
}

const NONE: CapabilityStore = { subscribe: () => () => {}, get: () => false };

function useCapability(client: HostClient | null, field: Capability): boolean {
  const store = client ? capabilityStore(client, field) : NONE;
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}

export function hostAddMachinePort(client: HostClient, tailnetPeers = false): AddMachinePort {
  return {
    listHosts: () => client.sshHostsList(),
    ...(tailnetPeers ? { listTailnetPeers: () => client.tailnetPeersList() } : {}),
    connect: (input) => client.sshConnect(input),
    forget: (alias) => client.sshForget(alias),
    lease: (leaseId, release) => client.lanLease(leaseId, release),
  };
}

/** The fleet as Add a machine matches tailnet devices against it: a device that is already a member opens that machine.
 * machines is the fleet snapshot's list, this computer first; this computer is never a tailnet peer of itself, so it is
 * left out (a peer sharing its name would otherwise open it). */
export function addMachineFleet(machines: ReadonlyArray<FleetMachine>, open: (nodeId: string) => void): AddMachineFleet {
  return {
    machines: machines.slice(1).map((m) => ({ nodeId: m.status.machine.nodeId, name: m.status.machine.name, online: machineOnline(m.status) })),
    open,
  };
}

/** Whether this host can add machines, functions that open the dialog (empty, or with a host filled in), and the dialog
 * to render. fleet: this fleet's machines and how to open one, so a tailnet device already in it is opened. */
export function useAddMachine(options?: { readonly onJoined?: () => void; readonly fleet?: AddMachineFleet }): {
  readonly available: boolean;
  readonly open: () => void;
  readonly openWithTarget: (target: string) => void;
  readonly dialog: ReactNode;
} {
  const client = useOptionalHostClient();
  const available = useCapability(client, "sshConnect");
  const tailnetPeers = useCapability(client, "tailnetPeers");
  // null while closed; the host field's first value while open.
  const [openTarget, setOpenTarget] = useState<string | null>(null);
  // Tailscale may have been turned on or off since the host last answered: read it again when the dialog opens.
  const identity = useMachineIdentity();
  const tailscaleOff = tailscaleOffKey(identity.state);
  const dialog =
    openTarget !== null && client ? (
      <AddMachineDialog
        port={hostAddMachinePort(client, tailnetPeers)}
        tailscaleOff={tailscaleOff}
        initialTarget={openTarget}
        fleet={options?.fleet}
        onJoined={() => {
          // The fleet grew: read this machine's identity again (its machine count) and tell the caller.
          if (identity.state.status !== "unsupported") void identity.refresh();
          options?.onJoined?.();
        }}
        onClose={() => setOpenTarget(null)}
      />
    ) : null;
  const openWithTarget = (target: string) => {
    setOpenTarget(target);
    // A read already under way may predate the change: a new read supersedes it (the store keeps the latest).
    if (identity.state.status !== "unsupported") void identity.refresh();
  };
  const open = () => openWithTarget("");
  return { available, open, openWithTarget, dialog };
}
