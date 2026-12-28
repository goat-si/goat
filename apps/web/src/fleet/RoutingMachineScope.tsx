// Fleet > Routing: whose routing (Tailscale proxy routing, CLI proxy) and Remote MCP Connect the section below sets up. This
// machine by default; another machine of the fleet through this host (host_status remoteFleetRouting), where its settings
// live and its client tokens are made and kept. A browser session opened from elsewhere keeps the band's own lock
// (isRemoteSession).
import { Fragment, useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { useClient, useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { useWebT } from "../i18n/index.ts";
import { setFleetRuntimeTarget } from "./fleetRuntimeClient.ts";
import { machineFleetRoutingFetch } from "./fleetRoutingMachineFetch.ts";
import { findLocalFleetMachine } from "./localMachine.ts";
import { fleetMachineOnline } from "@goat2/client";
import { RemoteMcpConnectBand } from "./RemoteMcpConnectBand.tsx";
import { setRemoteMcpTarget } from "./remoteMcpClient.ts";
import { useFleetFeed } from "./useFleetFeed.ts";

const NOTE = { color: "var(--goat2-muted, #5D5D5D)", fontSize: 13 } as const;

/** The stores' fetch while the chosen machine can't be reached: every call fails there, none reaches this host. */
const UNREACHABLE = (async () =>
  new Response(JSON.stringify({ code: "remote_unreachable", message: "" }), { status: 503 })) as unknown as typeof fetch;

type Target = Parameters<typeof setRemoteMcpTarget>[0];

function pointStores(target: Target): void {
  setRemoteMcpTarget(target);
  setFleetRuntimeTarget(target);
}

export interface RoutingMachineScopeProps {
  readonly isRemoteSession?: boolean | undefined;
  /** The routing body for the chosen machine, with its Remote MCP band in place. */
  readonly render: (remoteMcpBand: ReactNode) => ReactNode;
}

export function RoutingMachineScope({ isRemoteSession, render }: RoutingMachineScopeProps) {
  // Without a connected host (a standalone preview) there is no fleet to choose from: this host's routing only.
  if (useOptionalHostClient() === null) {
    return <>{render(<RemoteMcpConnectBand {...(isRemoteSession !== undefined ? { isRemoteSession } : {})} />)}</>;
  }
  return <MachineScope isRemoteSession={isRemoteSession} render={render} />;
}

function MachineScope({ isRemoteSession, render }: RoutingMachineScopeProps) {
  const tr = useWebT();
  const client = useClient();
  const { snapshot } = useFleetFeed();
  const capable = useHostCapability(client, "remoteFleetRouting") === true;
  const [selected, setSelected] = useState<string | null>(null);
  const local = findLocalFleetMachine(snapshot);
  const localId = local?.status.machine.nodeId ?? null;
  const others = (snapshot?.machines ?? []).filter((m) => m.status.machine.nodeId !== localId);
  // A chosen machine stays chosen even when it drops out of the fleet list for a moment: it reads as unavailable
  // until the person picks another, never as this machine.
  const target = selected === null ? null : (others.find((m) => m.status.machine.nodeId === selected) ?? null);
  const machine = target?.status.machine ?? null;
  const label = machine ? machine.name.trim() || machine.nodeId : (selected ?? "");
  const openable = machine !== null && capable && target !== null && fleetMachineOnline(target.status);
  // Before paint: the remounted body never shows the previous machine's routing under the new name.
  // oxlint-disable-next-line goat/react-effect-budget -- points the routing and Remote MCP stores at the chosen machine, and back at this host on leave
  useLayoutEffect(() => {
    // A chosen machine that can't be reached gets a target that refuses everything: nothing falls back to this host.
    pointStores(
      selected === null
        ? null
        : openable && machine
          ? { config: { baseUrl: "goat-machine://" + machine.nodeId, token: "" }, fetchImpl: machineFleetRoutingFetch(client, machine) }
          : { config: { baseUrl: "goat-machine-unavailable://" + selected, token: "" }, fetchImpl: UNREACHABLE },
    );
  }, [selected, openable, machine?.nodeId, client]); // eslint-disable-line react-hooks/exhaustive-deps -- one target per machine
  // oxlint-disable-next-line goat/react-effect-budget -- the routing section of another page reads this host again
  useEffect(() => () => pointStores(null), []);
  return (
    <div data-routing-machine-scope="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      {others.length > 0 ? (
        <label style={{ alignItems: "center", display: "flex", gap: 8, ...NOTE }}>
          {tr("fleet.remoteMcp.machineLabel")}
          <select
            className="goat2-select"
            data-routing-machine=""
            value={selected ?? ""}
            onChange={(event) => setSelected(event.target.value === "" ? null : event.target.value)}
          >
            <option value="">{local?.status.machine.name ?? ""}</option>
            {others.map((m) => (
              <option key={m.status.machine.nodeId} value={m.status.machine.nodeId}>
                {m.status.machine.name.trim() || m.status.machine.nodeId}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      {selected !== null && !openable ? (
        <div role="status" data-routing-unavailable="" style={NOTE}>
          {tr("fleet.remoteMcp.machineUnavailable", { machine: label })}
        </div>
      ) : (
        <>
          {machine ? (
            <div data-routing-on="" style={NOTE}>
              {tr("fleet.remoteMcp.machineNote", { machine: label })}
            </div>
          ) : null}
          {/* One body per chosen machine: drafts and a token revealed for one are gone when another is chosen. */}
          <Fragment key={selected ?? "this-machine"}>
            {render(<RemoteMcpConnectBand {...(isRemoteSession !== undefined ? { isRemoteSession } : {})} />)}
          </Fragment>
        </>
      )}
    </div>
  );
}
