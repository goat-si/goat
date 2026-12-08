// Fleet > Routing: whose Remote MCP Connect the band below sets up. This machine by default; another machine of the fleet
// through this host (host_status remoteFleetRouting), where its tokens are made and kept. A browser session opened from
// elsewhere keeps the band's own lock (isRemoteSession).
import { useEffect, useState } from "react";
import { useClient, useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { useWebT } from "../i18n/index.ts";
import { findLocalFleetMachine } from "./localMachine.ts";
import { RemoteMcpConnectBand } from "./RemoteMcpConnectBand.tsx";
import { setRemoteMcpTarget } from "./remoteMcpClient.ts";
import { machineRemoteMcpFetch } from "./remoteMcpMachineFetch.ts";
import { useFleetFeed } from "./useFleetFeed.ts";

const NOTE = { color: "var(--goat2-muted, #5D5D5D)", fontSize: 13 } as const;

/** The store's fetch while the chosen machine can't be reached: every call fails there, none reaches this host. */
const UNREACHABLE = (async () =>
  new Response(JSON.stringify({ code: "remote_unreachable", message: "" }), { status: 503 })) as unknown as typeof fetch;

export function RemoteMcpMachineScope({ isRemoteSession }: { readonly isRemoteSession?: boolean | undefined }) {
  // Without a connected host (a standalone preview) there is no fleet to choose from: this host's band only.
  if (useOptionalHostClient() === null) return <RemoteMcpConnectBand {...(isRemoteSession !== undefined ? { isRemoteSession } : {})} />;
  return <MachineScope isRemoteSession={isRemoteSession} />;
}

function MachineScope({ isRemoteSession }: { readonly isRemoteSession?: boolean | undefined }) {
  const tr = useWebT();
  const client = useClient();
  const { snapshot } = useFleetFeed();
  const capable = useHostCapability(client, "remoteFleetRouting") === true;
  const [selected, setSelected] = useState<string | null>(null);
  const localId = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const others = (snapshot?.machines ?? []).filter((m) => m.status.machine.nodeId !== localId);
  // A chosen machine stays chosen even when it drops out of the fleet list for a moment: it reads as unavailable
  // until the person picks another, never as this machine.
  const target = selected === null ? null : (others.find((m) => m.status.machine.nodeId === selected) ?? null);
  const machine = target?.status.machine ?? null;
  const label = machine ? machine.name.trim() || machine.nodeId : (selected ?? "");
  const openable = machine !== null && capable && target?.status.state === "online";
  // oxlint-disable-next-line goat/react-effect-budget -- points the Remote MCP store at the chosen machine, and back at this host on leave
  useEffect(() => {
    // A chosen machine that can't be reached gets a target that refuses everything: nothing falls back to this host.
    setRemoteMcpTarget(
      selected === null
        ? null
        : openable && machine
          ? { config: { baseUrl: "goat-machine://" + machine.nodeId, token: "" }, fetchImpl: machineRemoteMcpFetch(client, machine) }
          : { config: { baseUrl: "goat-machine-unavailable://" + selected, token: "" }, fetchImpl: UNREACHABLE },
    );
  }, [selected, openable, machine?.nodeId, client]); // eslint-disable-line react-hooks/exhaustive-deps -- one target per machine
  // oxlint-disable-next-line goat/react-effect-budget -- the band of another page reads this host again
  useEffect(() => () => setRemoteMcpTarget(null), []);
  const localName = findLocalFleetMachine(snapshot)?.status.machine.name ?? "";
  return (
    <div data-remote-mcp-scope="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      {others.length > 0 ? (
        <label style={{ alignItems: "center", display: "flex", gap: 8, ...NOTE }}>
          {tr("fleet.remoteMcp.machineLabel")}
          <select
            className="goat2-select"
            data-remote-mcp-machine=""
            value={selected ?? ""}
            onChange={(event) => setSelected(event.target.value === "" ? null : event.target.value)}
          >
            <option value="">{localName}</option>
            {others.map((m) => (
              <option key={m.status.machine.nodeId} value={m.status.machine.nodeId}>
                {m.status.machine.name.trim() || m.status.machine.nodeId}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      {selected !== null && !openable ? (
        <div role="status" data-remote-mcp-unavailable="" style={NOTE}>
          {tr("fleet.remoteMcp.machineUnavailable", { machine: label })}
        </div>
      ) : (
        <>
          {machine ? (
            <div data-remote-mcp-on="" style={NOTE}>
              {tr("fleet.remoteMcp.machineNote", { machine: label })}
            </div>
          ) : null}
          {/* One band per chosen machine: a token revealed for one is gone when another is chosen. */}
          <RemoteMcpConnectBand key={selected ?? "this-machine"} {...(isRemoteSession !== undefined ? { isRemoteSession } : {})} />
        </>
      )}
    </div>
  );
}
