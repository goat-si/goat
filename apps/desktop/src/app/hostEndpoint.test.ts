import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { hostEndpointOf, NO_HOST_ENDPOINT, sameHostEndpoint } from "./hostEndpoint.ts";

describe("host endpoint", () => {
  const announce = { wsUrl: "ws://127.0.0.1:47321/ws" };

  it("is the address and token of a ready host only", () => {
    assert.deepEqual(hostEndpointOf({ phase: "ready", announce, token: "t1" }), { wsUrl: announce.wsUrl, token: "t1", status: "ready" });
    for (const phase of ["stopped", "starting", "restarting"]) {
      assert.equal(hostEndpointOf({ phase, announce, token: "t1" }), NO_HOST_ENDPOINT, phase);
    }
    for (const phase of ["blocked", "stuck", "crash-loop", "exited", "stopping"]) {
      assert.deepEqual(hostEndpointOf({ phase, announce, token: "t1" }), { wsUrl: null, token: null, status: "down" }, phase);
    }
  });

  it("never hands out an address without a token (authenticated endpoint only)", () => {
    assert.equal(hostEndpointOf({ phase: "ready", announce, token: null }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce, token: "" }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce: null, token: "t1" }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce: { wsUrl: "" }, token: "t1" }), NO_HOST_ENDPOINT);
  });

  it("publishes and clears the attached service version", () => {
    const service = hostEndpointOf({ phase: "ready", announce: { ...announce, serviceVersion: "1.2.0" }, token: "t1" });
    assert.equal(service.serviceVersion, "1.2.0");
    assert.ok(!sameHostEndpoint(service, hostEndpointOf({ phase: "ready", announce, token: "t1" })));
    assert.equal(hostEndpointOf({ phase: "restarting", announce: { ...announce, serviceVersion: "1.2.0" }, token: "t1" }).serviceVersion, undefined);
  });

  it("compares address, token and status", () => {
    const endpoint = hostEndpointOf({ phase: "ready", announce, token: "t1" });
    assert.ok(sameHostEndpoint(endpoint, { wsUrl: announce.wsUrl, token: "t1", status: "ready" }));
    assert.ok(!sameHostEndpoint(endpoint, { wsUrl: announce.wsUrl, token: "t2", status: "ready" }));
    assert.ok(!sameHostEndpoint(NO_HOST_ENDPOINT, hostEndpointOf({ phase: "crash-loop", announce: null, token: null })));
  });
});

describe("a host that could not bind its port (#5624)", () => {
  // The supervisor keeps the host's last stderr line (hostSupervisor.ts onError); this is goat2-host-kit's AddrInUse text.
  const busy = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";

  it("is down with reasonKind port_busy and the port, the raw line kept as the reason", () => {
    assert.deepEqual(hostEndpointOf({ phase: "crash-loop", announce: null, token: null, lastError: busy }), {
      wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874,
    });
  });

  it("names only goat2-host's own line as port busy", () => {
    for (const reason of [
      "listen EADDRINUSE: address already in use 127.0.0.1:4312",
      "bind 127.0.0.1:3874: Permission denied (os error 13)",
      "goat2-host: port 99999 is already used by another server on this machine (x)",
    ]) {
      const endpoint = hostEndpointOf({ phase: "exited", announce: null, token: null, lastError: reason });
      assert.equal(endpoint.reasonKind, undefined, reason);
      assert.equal(endpoint.port, undefined, reason);
    }
  });

  it("tells a port-busy endpoint from a plain one with the same reason text", () => {
    const busyEndpoint = hostEndpointOf({ phase: "crash-loop", announce: null, token: null, lastError: busy });
    assert.ok(!sameHostEndpoint(busyEndpoint, { wsUrl: null, token: null, status: "down", reason: busy }));
  });

  it("matches the line goat2-host prints (crates/goat2-host-kit/src/net.rs)", async () => {
    const { readFileSync } = await import("node:fs");
    const net = readFileSync(new URL("../../../../crates/goat2-host-kit/src/net.rs", import.meta.url), "utf8");
    assert.match(net, /"port \{port\} is already used by another server on this machine \(\{err\}\)"/);
  });
});
