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
