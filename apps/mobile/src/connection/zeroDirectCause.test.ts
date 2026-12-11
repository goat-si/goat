import { describe, expect, it } from "vite-plus/test";

import { zeroDirectCause } from "./zeroDirectCause";

const granted = { permission: "granted", browsing: false, advertised: true, resolved: true, lastResult: "resolved" } as const;

describe("zeroDirectCause", () => {
  it("names nothing while the session is direct", () => {
    expect(zeroDirectCause({ path: "direct", hostMode: "off", lan: { ...granted, permission: "denied" } })).toBeNull();
  });

  it("says the computer's LAN mode is off before anything the phone saw", () => {
    expect(zeroDirectCause({ path: "relay", hostMode: "off", lan: null })).toBe("lan_mode_off");
    expect(zeroDirectCause({ path: "relay", hostMode: "tailnet", lan: { ...granted, permission: "denied" } })).toBe("lan_mode_off");
  });

  it("names a denied Local Network permission", () => {
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: { ...granted, permission: "denied" } })).toBe("permission_denied");
    expect(zeroDirectCause({ path: null, hostMode: null, lan: { ...granted, lastResult: "denied" } })).toBe("permission_denied");
  });

  it("names a node found on the network that did not answer in time", () => {
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: { ...granted, resolved: false, lastResult: "timeout" } })).toBe("timeout");
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: { ...granted, resolved: false, lastResult: "unusable" } })).toBe("timeout");
  });

  it("names a node mDNS did not find once a browse ended, and waits while it still browses", () => {
    const missing = { ...granted, advertised: false, resolved: false, lastResult: "" } as const;
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: missing })).toBe("mdns_not_found");
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: { ...missing, browsing: true } })).toBeNull();
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: { ...missing, permission: "unknown" } })).toBeNull();
  });

  it("names nothing it cannot tell (no LAN diagnostics on this platform, or a node it reached)", () => {
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: null })).toBeNull();
    expect(zeroDirectCause({ path: "relay", hostMode: "lan", lan: granted })).toBeNull();
  });
});
