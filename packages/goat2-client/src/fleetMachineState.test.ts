import type { FleetMachine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { fleetMachineOnline, fleetMachineState } from "./index.ts";

const status = (state: FleetMachine["status"]["state"], enabled?: boolean): FleetMachine["status"] => ({
  machine: { nodeId: "n", name: "Laptop" },
  state,
  ...(enabled !== undefined ? { enabled } : {}),
});

describe("fleetMachineState (#4778)", () => {
  it("reads a machine switched Off here as switched off, whatever presence the host sends", () => {
    expect(fleetMachineState(status("online", false))).toBe("switched_off");
    expect(fleetMachineState(status("offline", false))).toBe("switched_off");
    expect(fleetMachineOnline(status("online", false))).toBe(false);
  });

  it("keeps the host's state when the switch is On or the host has no switch", () => {
    expect(fleetMachineState(status("online", true))).toBe("online");
    expect(fleetMachineState(status("goat_off"))).toBe("goat_off");
    expect(fleetMachineState(undefined)).toBeUndefined();
    expect(fleetMachineOnline(status("online"))).toBe(true);
    expect(fleetMachineOnline(status("offline", true))).toBe(false);
  });
});
