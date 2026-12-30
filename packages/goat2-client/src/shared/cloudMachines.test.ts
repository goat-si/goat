import { describe, expect, it } from "vitest";

import {
  BOAT_MACHINE_STATUS_LABEL,
  type CloudMachineStatusInput,
  identifyBoatMachine,
} from "./cloudMachines.ts";

type Record = CloudMachineStatusInput & { readonly provider: "boat" };
const record = (overrides: Partial<Record> = {}): Record => ({
  provider: "boat",
  deletePending: false,
  presence: "present",
  state: "running",
  ...overrides,
});

describe("identifyBoatMachine", () => {
  it("collapses Boat's lifecycle into what a user can act on", () => {
    const states = [
      ["ready", "running"],
      ["idle", "running"],
      ["running", "running"],
      ["init", "starting"],
      ["provisioning", "starting"],
      ["provisioned", "starting"],
      ["cloning", "starting"],
      ["archiving", "stopping"],
      ["archived", "stopped"],
      ["error", "failed"],
      ["cancelled", "cancelled"],
    ] as const;
    for (const [state, status] of states) {
      expect(identifyBoatMachine({ record: record({ state }), aliases: [] })?.status, state).toBe(
        status,
      );
    }
  });

  it("lets a pending delete and Boat's own answer outrank the last state", () => {
    expect(
      identifyBoatMachine({
        record: record({ deletePending: true, presence: "not_found" }),
        aliases: [],
      })?.status,
    ).toBe("deleting");
    expect(
      identifyBoatMachine({ record: record({ presence: "not_found" }), aliases: [] })?.status,
    ).toBe("gone");
    expect(
      identifyBoatMachine({ record: record({ presence: "unknown" }), aliases: [] })?.status,
    ).toBe("unknown");
    expect(identifyBoatMachine({ record: record({ state: null }), aliases: [] })?.status).toBe(
      "unknown",
    );
  });

  it("keeps the words Settings has always shown", () => {
    const archived = identifyBoatMachine({ record: record({ state: "archived" }), aliases: [] });
    const cloning = identifyBoatMachine({ record: record({ state: "cloning" }), aliases: [] });
    expect(archived && BOAT_MACHINE_STATUS_LABEL[archived.status]).toBe("Stopped");
    expect(cloning && BOAT_MACHINE_STATUS_LABEL[cloning.status]).toBe("Starting");
  });

  it("trusts the record over any alias", () => {
    expect(
      identifyBoatMachine({ record: record({ state: "archived" }), aliases: ["devbox"] }),
    ).toEqual({
      status: "stopped",
      source: "record",
    });
  });

  it("falls back to the reserved alias prefix, in any case, with the state unknown", () => {
    expect(identifyBoatMachine({ record: null, aliases: ["devbox", "Boat-bx_23456789"] })).toEqual({
      status: "unknown",
      source: "alias",
    });
    expect(identifyBoatMachine({ record: null, aliases: ["boatyard", "my-boat-box"] })).toBeNull();
    expect(identifyBoatMachine({ record: null, aliases: [] })).toBeNull();
  });
});
