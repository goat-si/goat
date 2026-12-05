// Add a machine entry points (Fleet header, Settings › Machines): shown only while the host advertises
// host_status.sshConnect (PART1 split-feature switch), opening the AddMachineDialog against this host.
import { useState, useSyncExternalStore, type ReactNode } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { AddMachineDialog, type AddMachinePort } from "./AddMachineDialog.tsx";

type CapabilityStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => boolean };
const stores = new WeakMap<HostClient, CapabilityStore>();

function capabilityStore(client: HostClient): CapabilityStore {
  let store = stores.get(client);
  if (!store) {
    let enabled = false;
    store = {
      subscribe: (cb) =>
        client.watchSshConnectCapability((value) => {
          enabled = value === true;
          cb();
        }),
      get: () => enabled,
    };
    stores.set(client, store);
  }
  return store;
}

const NONE: CapabilityStore = { subscribe: () => () => {}, get: () => false };

export function hostAddMachinePort(client: HostClient): AddMachinePort {
  return {
    listHosts: () => client.sshHostsList(),
    connect: (input) => client.sshConnect(input),
    forget: (alias) => client.sshForget(alias),
  };
}

/** Whether this host can add machines, a function that opens the dialog, and the dialog to render. */
export function useAddMachine(): { readonly available: boolean; readonly open: () => void; readonly dialog: ReactNode } {
  const client = useOptionalHostClient();
  const store = client ? capabilityStore(client) : NONE;
  const available = useSyncExternalStore(store.subscribe, store.get, store.get);
  const [isOpen, setOpen] = useState(false);
  const dialog =
    isOpen && client ? <AddMachineDialog port={hostAddMachinePort(client)} onClose={() => setOpen(false)} /> : null;
  return { available, open: () => setOpen(true), dialog };
}
