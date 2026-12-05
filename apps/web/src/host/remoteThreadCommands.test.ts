import { describe, expect, it } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { HostStatus } from "./hostStatus.ts";
import { limitRecoverySupported } from "./remoteThreadCommands.ts";

describe("limit recovery capability", () => {
  it("requires the local host and the online owner by node id", () => {
    const status = { limitRecoveryCommands: true } as HostStatus;
    const machine = { nodeId: "owner", name: "Owner" };
    const fleet: FleetSnapshot = { machines: [
      { status: { machine: { nodeId: "other", name: "Other" }, state: "online", limitRecoveryCommands: true } },
      { status: { machine, state: "online", limitRecoveryCommands: false } },
    ] };
    expect(limitRecoverySupported(status, null)).toBe(true);
    expect(limitRecoverySupported(null, fleet, machine)).toBe(false);
    expect(limitRecoverySupported(status, fleet, machine)).toBe(false);
    expect(limitRecoverySupported(status, { machines: [{ status: { machine, state: "online", limitRecoveryCommands: true } }] }, machine)).toBe(true);
    expect(limitRecoverySupported(status, { machines: [{ status: { machine, state: "offline", limitRecoveryCommands: true } }] }, machine)).toBe(false);
  });
});
