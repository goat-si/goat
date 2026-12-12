import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { remoteMachineKey } from "../../lib/fleetMachineKey";
import {
  listNewTaskFleetMachines,
  newTaskFleetMachineServerConfig,
  newTaskFleetMachineStatus,
  newTaskFleetTarget,
} from "./new-task-fleet-machines";

type Machine = Parameters<typeof newTaskFleetMachineStatus>[0];
const machine = (nodeId: string, status: Record<string, unknown> = {}, extra: Record<string, unknown> = {}) =>
  ({ status: { machine: { nodeId, name: nodeId }, state: "online", ...status }, ...extra }) as Machine;

describe("New Thread's fleet machines", () => {
  it("reads a machine's status as the desktop's Run on picker does", () => {
    expect(newTaskFleetMachineStatus(machine("a"))).toBe("online");
    // An idle link of a last-known record is woken by the pick (#5517 Bug 3, #5528).
    expect(newTaskFleetMachineStatus(machine("a", { link: { phase: "idle" } }, { cached: true }))).toBe("online");
    expect(newTaskFleetMachineStatus(machine("a", { link: { phase: "reconnecting" } }, { cached: true }))).toBe(
      "connecting",
    );
    expect(newTaskFleetMachineStatus(machine("a", {}, { cached: true }))).toBe("connecting");
    expect(newTaskFleetMachineStatus(machine("a", { state: "offline" }))).toBe("offline");
    expect(newTaskFleetMachineStatus(machine("a", { state: "goat_off" }))).toBe("switched_off");
    expect(newTaskFleetMachineStatus(machine("a", { enabled: false }))).toBe("switched_off");
    expect(newTaskFleetMachineStatus(machine("a", { state: "update_needed" }))).toBe("update_needed");
  });

  it("lists each machine once, from the preferred connected host, never a paired one or its relaying host", () => {
    const snapshots = [
      { environmentId: "hub-b", localNodeId: "hub-b", machines: [machine("hub-b"), machine("lidge"), machine("hub-a")] },
      { environmentId: "hub-a", localNodeId: "hub-a", machines: [machine("hub-a"), machine("lidge"), machine("ssh-box")] },
      { environmentId: "hub-c", localNodeId: "hub-c", machines: [machine("hub-c"), machine("far-away")] },
    ];
    const listed = listNewTaskFleetMachines({
      snapshots,
      connectedTransportIds: new Set(["hub-a", "hub-b"]),
      pairedEnvironmentIds: new Set(["hub-a", "hub-b", "hub-c"]),
      preferredTransportId: EnvironmentId.make("hub-a"),
    });
    expect(listed.map((entry) => [entry.label, entry.transportEnvironmentId])).toEqual([
      ["lidge", "hub-a"],
      ["ssh-box", "hub-a"],
    ]);
    expect(listed[0]!.environmentId).toBe(remoteMachineKey(EnvironmentId.make("hub-a"), "lidge"));
  });

  it("keeps naming a chosen machine that left the fleet, as unreachable", () => {
    const key = remoteMachineKey(EnvironmentId.make("home"), "mac-studio");
    expect(newTaskFleetTarget(key, [])).toEqual({
      environmentId: key,
      transportEnvironmentId: "home",
      machine: { nodeId: "mac-studio", name: "mac-studio" },
      label: "mac-studio",
      status: "offline",
    });
    expect(newTaskFleetTarget(EnvironmentId.make("home"), [])).toBeNull();
  });

  it("reads a fleet machine's models without the relaying host's folders", () => {
    const transport = {
      providers: [{ instanceId: "home" }],
      scratchWorkspaceRoot: "/Users/jun/.goat2/scratch",
      newProjectsRoot: "/Users/jun/Developer",
      cwd: "/Users/jun",
    } as unknown as Parameters<typeof newTaskFleetMachineServerConfig>[0];
    const providers = [{ instanceId: "codex" }] as unknown as Parameters<typeof newTaskFleetMachineServerConfig>[1];
    const config = newTaskFleetMachineServerConfig(transport, providers);
    expect(config?.providers).toBe(providers);
    expect(config).not.toHaveProperty("scratchWorkspaceRoot");
    expect(config).not.toHaveProperty("newProjectsRoot");
    expect(newTaskFleetMachineServerConfig(null, providers)).toBeNull();
  });
});
