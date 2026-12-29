import { describe, expect, it } from "vitest";
import type { LanConnectionsStatus } from "@goat2/contracts-rs";
import { directModeOf, readLanConnections } from "./directMode.ts";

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
