import { describe, expect, it } from "vitest";
import { diagnoseDirect, type DirectDiagnosisInput } from "./directDiagnosis.ts";

const base: DirectDiagnosisInput = {
  deviceOnline: true,
  connected: true,
  path: "direct",
  candidates: ["100.101.1.2:47021", "192.168.1.5:47021"],
  hasRelays: true,
  phoneTailnet: true,
  hostMode: "lan",
  failure: null,
};
const diagnose = (patch: Partial<DirectDiagnosisInput>) => diagnoseDirect({ ...base, ...patch });

describe("diagnoseDirect", () => {
  it("names a live direct session direct", () => {
    expect(diagnose({})).toEqual({ kind: "direct", reason: "direct" });
  });

  it("explains why a live session went through a relay", () => {
    expect(diagnose({ path: "relay", candidates: [] })).toEqual({ kind: "relay-only", reason: "no-candidates" });
    expect(diagnose({ path: "relay", hostMode: "off" })).toEqual({ kind: "relay-only", reason: "host-off" });
    expect(diagnose({ path: "relay", candidates: ["100.101.1.2:47021"], phoneTailnet: false })).toEqual({
      kind: "relay-only",
      reason: "phone-tailnet-off",
    });
    expect(diagnose({ path: "relay" })).toEqual({ kind: "relay-only", reason: "relay-first" });
  });

  it("says nothing it cannot know: a live session whose path is unknown", () => {
    expect(diagnose({ path: null })).toBeNull();
  });

  it("puts the phone's own network first", () => {
    expect(diagnose({ deviceOnline: false, connected: false, failure: "not-admitted" })).toEqual({
      kind: "offline",
      reason: "phone-offline",
    });
  });

  it("names a refused key an auth mismatch, and keeps an old node's plain 4401 apart from a definite one", () => {
    expect(diagnose({ connected: false, path: null, failure: "not-listed" })).toEqual({
      kind: "auth-mismatch",
      reason: "not-listed",
    });
    expect(diagnose({ connected: false, path: null, failure: "not-admitted" })).toEqual({
      kind: "auth-mismatch",
      reason: "not-admitted",
    });
  });

  it("calls GOAT not running on the machine offline, never an auth mismatch", () => {
    expect(diagnose({ connected: false, path: null, failure: "unregistered" })).toEqual({
      kind: "offline",
      reason: "goat-not-running",
    });
  });

  it("leaves busy, over-cap and unknown failures to the existing notices", () => {
    for (const failure of ["busy", "over-cap", "other"] as const) {
      expect(diagnose({ connected: false, path: null, failure })).toBeNull();
    }
  });

  it("tells a tailnet the phone is not on from a machine that did not answer", () => {
    const down = { connected: false, path: null, failure: "unreachable" as const, candidates: ["100.101.1.2:47021"] };
    expect(diagnose({ ...down, hasRelays: false, phoneTailnet: false })).toEqual({
      kind: "tailnet-unreachable",
      reason: "phone-tailnet-off",
    });
    expect(diagnose({ ...down, hasRelays: false })).toEqual({ kind: "tailnet-unreachable", reason: "machine-silent" });
    expect(diagnose({ ...down, candidates: ["studio.tail1234.ts.net:47021"], hasRelays: false })).toEqual({
      kind: "tailnet-unreachable",
      reason: "machine-silent",
    });
  });

  it("calls a machine no path reached offline, and a relay's node offline answer too", () => {
    expect(diagnose({ connected: false, path: null, failure: "node-offline", candidates: [] })).toEqual({
      kind: "offline",
      reason: "machine-offline",
    });
    expect(diagnose({ connected: false, path: null, failure: "unreachable", candidates: ["192.168.1.5:47021"], hasRelays: false })).toEqual({
      kind: "offline",
      reason: "machine-unreachable",
    });
    expect(diagnose({ connected: false, path: null, failure: "node-offline" })).toEqual({
      kind: "offline",
      reason: "machine-offline",
    });
  });

  it("waits for an attempt to end before naming a failure", () => {
    expect(diagnose({ connected: false, path: null, failure: null })).toBeNull();
  });
});
