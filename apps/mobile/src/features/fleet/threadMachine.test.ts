import { EnvironmentId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";
import { buildFleetMachineSummaries, computeFleetCounts } from "./fleetModel";
import {
  machineTransportId,
  remoteMachineKey,
  threadMachineKey,
  threadMachineLabel,
} from "./threadMachine";

describe("remote machines", () => {
  it("lists and counts each remote card under its named machine, without counting it on the transport", () => {
    const environmentId = EnvironmentId.make("paired");
    const threads = ["alpha", "beta"].map((nodeId) => ({
      environmentId,
      id: `goat2-remote:${nodeId}:shared`,
      archivedAt: null,
      deletedAt: null,
      hasPendingApprovals: nodeId === "alpha",
      source: {
        status: "idle" as const,
        pendingRuntimeRequest: null,
        remoteMachine: { nodeId, name: `Machine ${nodeId}` },
      },
    }));
    const machines = buildFleetMachineSummaries(
      [{ environmentId, label: "Paired", connectionState: "connected" }],
      { threads, inboxRefs: [{ environmentId, threadId: threads[0]!.id }] },
    );
    expect(machines).toMatchObject([
      { label: "Paired", waitingCount: 0 },
      { label: "Machine alpha", waitingCount: 1, status: "online" },
      { label: "Machine beta", waitingCount: 0, status: "online" },
    ]);
    expect(computeFleetCounts(machines)).toMatchObject({ total: 3, online: 3, needsYou: 1 });
    expect(threadMachineKey(threads[1]!)).toBe(remoteMachineKey(environmentId, "beta"));
    expect(threads.map((thread) => threadMachineLabel(thread, "Paired"))).toEqual([
      "Machine alpha",
      "Machine beta",
    ]);
    expect(machineTransportId(threadMachineKey(threads[1]!))).toBe(environmentId);
  });
});
