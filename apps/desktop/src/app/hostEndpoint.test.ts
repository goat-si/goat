import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { hostEndpointOf, NO_HOST_ENDPOINT } from "./hostEndpoint.ts";

describe("host endpoint", () => {
  const announce = { wsUrl: "ws://127.0.0.1:47321/ws" };

  it("never hands out an address without a token (authenticated endpoint only)", () => {
    assert.equal(hostEndpointOf({ phase: "ready", announce, token: null }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce, token: "" }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce: null, token: "t1" }), NO_HOST_ENDPOINT);
    assert.equal(hostEndpointOf({ phase: "ready", announce: { wsUrl: "" }, token: "t1" }), NO_HOST_ENDPOINT);
  });
});

describe("a host that could not bind its port (#5624)", () => {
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

  // The supervisor keeps the host's last stderr line (hostSupervisor.ts onError); this is goat2-host-kit's AddrInUse text.
  const busy = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";

  it("is down with reasonKind port_busy and the port, the raw line kept as the reason", () => {
    assert.deepEqual(hostEndpointOf({ phase: "crash-loop", announce: null, token: null, lastError: busy }), {
      wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874,
    });
  });
});
