import { describe, expect, it } from "vitest";
import type { LanConnectionsStatus } from "@goat2/contracts-rs";
import { directModeNotes, directModeOf, listenerAddress, readLanConnections } from "./directMode.ts";

const lan = (patch: Partial<LanConnectionsStatus>): LanConnectionsStatus => ({ enabled: true, ...patch });

describe("directModeOf", () => {
  it("reads the person's mode, then the v1.12 switch, and Windows is off", () => {
    expect(directModeOf(lan({ mode: "tailnet" }))).toBe("tailnet");
    expect(directModeOf(lan({ setting: true }))).toBe("lan");
    expect(directModeOf(lan({ setting: false, enabled: false }))).toBe("off");
    expect(directModeOf(lan({ mode: "lan", relayOnly: true }))).toBe("off");
    expect(directModeOf(lan({ mode: "tailnet", relayOnly: true }))).toBe("tailnet");
    expect(directModeOf(lan({ enabled: false }))).toBeNull();
    expect(directModeOf(null)).toBeNull();
  });
});

describe("listenerAddress", () => {
  it("is Pen's address only", () => {
    expect(listenerAddress("100.64.0.1:47021")).toBe("100.64.0.1:47021");
    for (const value of [undefined, "", " ", "off", "failed"]) expect(listenerAddress(value)).toBeNull();
  });
});

describe("directModeNotes", () => {
  it("says Windows is relay only when off, and shows tailnet status when tailnet is selected", () => {
    expect(directModeNotes(lan({ relayOnly: true, reason: "relayless", direct: "failed" }), "off")).toEqual([{ kind: "relay-only" }]);
    expect(directModeNotes(lan({ relayOnly: true, mode: "tailnet", direct: "100.64.0.1:47021" }), "tailnet")).toEqual([
      { kind: "relay-only" },
      { kind: "listening", address: "100.64.0.1:47021" },
    ]);
    expect(directModeNotes(lan({ relayOnly: true, mode: "tailnet", direct: "failed", directError: "tailscale serve refused" }), "tailnet")).toEqual([
      { kind: "relay-only" },
      { kind: "failed", message: "tailscale serve refused" },
    ]);
  });

  it("follows TS-2's row: relayless, lease, failure or the listening address", () => {
    expect(directModeNotes(lan({ reason: "relayless", direct: "100.64.0.1:47021" }), "tailnet")).toEqual([
      { kind: "relayless" },
      { kind: "listening", address: "100.64.0.1:47021" },
    ]);
    expect(directModeNotes(lan({ reason: "relayless", leased: true, direct: "0.0.0.0:47021" }), "off")).toEqual([
      { kind: "leased" },
      { kind: "listening", address: "0.0.0.0:47021" },
    ]);
    expect(directModeNotes(lan({ leased: true }), "lan")).toEqual([]);
    expect(directModeNotes(lan({ direct: "failed", directError: "address in use" }), "lan")).toEqual([
      { kind: "failed", message: "address in use" },
    ]);
    expect(directModeNotes(lan({ direct: "100.64.0.1:47021" }), "off")).toEqual([]);
  });
});

describe("readLanConnections", () => {
  it("keeps the fields a host sends and drops what does not fit the contract", () => {
    expect(
      readLanConnections({
        lanConnections: { enabled: true, setting: true, mode: "tailnet", leased: false, reason: "relayless", direct: "100.64.0.1:47021", extra: 1 },
      }),
    ).toEqual({ enabled: true, setting: true, mode: "tailnet", leased: false, reason: "relayless", direct: "100.64.0.1:47021" });
    expect(readLanConnections({ lanConnections: { enabled: false, relayOnly: true, direct: "failed", directError: "in use" } })).toEqual({
      enabled: false,
      relayOnly: true,
      direct: "failed",
      directError: "in use",
    });
    expect(readLanConnections({ lanConnections: { enabled: true, mode: "everything" } })).toEqual({ enabled: true });
  });

  it("is null for a host without the switch or a malformed value", () => {
    expect(readLanConnections({})).toBeNull();
    expect(readLanConnections(null)).toBeNull();
    expect(readLanConnections({ lanConnections: { mode: "lan" } })).toBeNull();
    expect(readLanConnections({ lanConnections: "on" })).toBeNull();
  });
});
