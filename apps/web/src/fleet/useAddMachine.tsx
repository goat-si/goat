// Add a machine entry points (Fleet header, Settings > Machines): shown when the host advertises
// sshConnect, machineInvite, or codeJoin capabilities, opening the AddMachineDialog against this host.
import { useState, useSyncExternalStore, type ReactNode } from "react";
import type { FleetMachine } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { tailscaleOffKey } from "../identity/tailscaleReach.ts";
import type {
  AddMachineDialog as AddMachineDialogComponent,
  AddMachineFleet,
  AddMachineIdentityInfo,
  AddMachinePort,
} from "./AddMachineDialog.tsx";
import { fleetMachineOnline } from "@goat2/client";
import { resolveHostHttpConfig } from "./fleetControlClient.ts";
import { fetchFleetRuntimeStatus } from "./fleetRuntimeClient.ts";
import { dispatchToMachine } from "./dispatchToMachine.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";

// Perf-R6 entry split: the Add a machine dialog (SSH, Pen invite, Tailscale and code join tabs) is its own chunk, fetched
// when an entry point opens it. Each open mounts it afresh, so an open after a failed load fetches the chunk again.
const AddMachineDialog = deferredSurface<Parameters<typeof AddMachineDialogComponent>[0]>(
  () => import("./AddMachineDialog.tsx").then((m) => m.AddMachineDialog),
  // Dismissing the failure closes the dialog, so the next open mounts it afresh and fetches again.
  { failed: ({ retry, onClose }) => <DeferredLoadFailedToast retry={retry} onCancel={onClose} /> },
);
/** Fetch the dialog ahead of an open (pointing at or focusing Add a machine). Never rejects: a failed fetch shows on open. */
export const prefetchAddMachineDialog = (): Promise<void> => AddMachineDialog.preload().catch(() => undefined);

type CapabilityStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => boolean };
type Capability = "sshConnect" | "tailnetPeers" | "codeJoin" | "machineInvite";
const stores = new WeakMap<HostClient, Partial<Record<Capability, CapabilityStore>>>();

function capabilityStore(client: HostClient, field: Capability): CapabilityStore {
  const byField = stores.get(client) ?? {};
  stores.set(client, byField);
  let store = byField[field];
  if (!store) {
    let enabled = false;
    const watch =
      field === "sshConnect"
        ? client.watchSshConnectCapability.bind(client)
        : field === "tailnetPeers"
          ? client.watchTailnetPeersCapability.bind(client)
          : field === "codeJoin"
            ? client.watchCodeJoinCapability.bind(client)
            : client.watchMachineInviteCapability.bind(client);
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

export function hostAddMachinePort(
  client: HostClient,
  caps: boolean | { readonly tailnetPeers?: boolean; readonly codeJoin?: boolean; readonly machineInvite?: boolean } = false,
): AddMachinePort {
  const resolved = typeof caps === "boolean" ? { tailnetPeers: caps } : caps;
  return {
    listHosts: () => client.sshHostsList(),
    ...(resolved.tailnetPeers ? {
      listTailnetPeers: async () => {
        const answer = await client.tailnetPeersList();
        if (!answer.ok || answer.value.tailscale !== "stopped") return answer;
        const config = resolveHostHttpConfig();
        if (config === null) return answer;
        const runtime = await fetchFleetRuntimeStatus(config).catch(() => null);
        return runtime?.tailscale.statusReason === "not_logged_in"
          ? { ok: true, value: { ...answer.value, needsLogin: true } }
          : answer;
      },
    } : {}),
    connect: (input) => client.sshConnect(input),
    forget: (alias) => client.sshForget(alias),
    lease: (leaseId, release) => client.lanLease(leaseId, release),
    ...(resolved.machineInvite
      ? {
          createInvite: () => client.machineInviteCreate(),
          joinInvite: (input) => client.machineJoinInvite(input),
        }
      : {}),
    ...(resolved.codeJoin
      ? {
          codeJoinStart: (input) => client.codeJoinStart(input),
          codeJoinFinish: (joinId, confirm) => client.codeJoinFinish(joinId, confirm),
        }
      : {}),
  };
}

/** The fleet as Add a machine matches tailnet devices against it: a device that is already a member opens that machine.
 * machines is the fleet snapshot's list, this computer first; this computer is never a tailnet peer of itself, so it is
 * left out (a peer sharing its name would otherwise open it). */
export function addMachineFleet(machines: ReadonlyArray<FleetMachine>, open: (nodeId: string) => void): AddMachineFleet {
  return {
    machines: machines.slice(1).map((m) => ({
      nodeId: m.status.machine.nodeId,
      name: m.status.machine.name,
      online: fleetMachineOnline(m.status),
      penNodeId: m.penNodeId ?? null,
    })),
    open,
  };
}

/** Whether this host can add machines, functions that open the dialog (empty, or with a host filled in), and the dialog
 * to render. fleet: this fleet's machines and how to open one, so a tailnet device already in it is opened. */
export function useAddMachine(options?: {
  readonly onJoined?: () => void;
  readonly fleet?: AddMachineFleet;
  readonly allowDispatch?: boolean;
}): {
  readonly available: boolean;
  readonly sshAvailable: boolean;
  readonly open: () => void;
  readonly openWithTarget: (target: string) => void;
  readonly dialog: ReactNode;
} {
  const client = useOptionalHostClient();
  const sshConnect = useCapability(client, "sshConnect");
  const tailnetPeers = useCapability(client, "tailnetPeers");
  const codeJoin = useCapability(client, "codeJoin");
  const machineInvite = useCapability(client, "machineInvite");
  const available = sshConnect || machineInvite || codeJoin;
  // null while closed; the host field's first value while open.
  const [openTarget, setOpenTarget] = useState<string | null>(null);
  const [openCount, setOpenCount] = useState(0);
  // Tailscale may have been turned on or off since the host last answered: read it again when the dialog opens.
  const identity = useMachineIdentity();
  const tailscaleOff = tailscaleOffKey(identity.state);
  const identityInfo: AddMachineIdentityInfo | undefined =
    identity.state.status === "ready"
      ? {
          machines: identity.state.identity.machines,
          account: identity.state.identity.account,
          machineName: identity.state.identity.machineName ?? null,
        }
      : undefined;
  const dialog =
    openTarget !== null && client ? (
      <AddMachineDialog
        key={openCount}
        port={hostAddMachinePort(client, { tailnetPeers, codeJoin, machineInvite })}
        tailscaleOff={tailscaleOff}
        initialTarget={openTarget}
        fleet={options?.fleet}
        identity={identityInfo}
        onJoined={(result) => {
          // The fleet grew: wake the newly joined peer (#5517 Bug 3), refresh identity, and tell the caller.
          if (result?.machine) void client.openMachine?.(result.machine);
          if (identity.state.status !== "unsupported") void identity.refresh();
          options?.onJoined?.();
        }}
        onDispatchMachine={
          options?.allowDispatch === false
            ? undefined
            : (machine) => {
                dispatchToMachine(machine, {
                  client,
                  onBeforeOpen: () => setOpenTarget(null),
                });
              }
        }
        onClose={() => setOpenTarget(null)}
      />
    ) : null;
  const openWithTarget = (target: string) => {
    AddMachineDialog.preload().catch(() => undefined);
    // A new open (not a new target for the open dialog) mounts the dialog afresh.
    if (openTarget === null) setOpenCount((count) => count + 1);
    setOpenTarget(target);
    // A read already under way may predate the change: a new read supersedes it (the store keeps the latest).
    if (identity.state.status !== "unsupported") void identity.refresh();
  };
  const open = () => openWithTarget("");
  return { available, sshAvailable: sshConnect, open, openWithTarget, dialog };
}
