// Depth-6 recursive scrub of raw CDP payloads (cdpPayloadScrub.ts).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { CDP_SCRUB_MAX_DEPTH, CDP_SCRUB_MAX_NODES, CDP_SCRUBBED, scrubCdpPayload } from "./cdpPayloadScrub.ts";
import { COOKIE, nestedNetworkPayload } from "./testing/nestedCdpNetworkPayload.ts";

test("B-1: the depth-6 scrub strips cookie and auth fields at every depth and fails closed below it", () => {
  const scrubbed = scrubCdpPayload(nestedNetworkPayload());
  const json = JSON.stringify(scrubbed);
  assert.ok(!json.includes("SECRETCOOKIEVALUE42"), json);
  assert.ok(!json.includes("SECRETBEARERTOKEN42"), json);
  assert.ok(!json.includes(Buffer.from(`set-cookie: ${COOKIE}`).toString("base64")), json);
  // Shape survives: ids, scalars and harmless headers stay; sensitive header names keep a redacted value.
  const request = (scrubbed as { request: { url: string; headers: Record<string, string> } }).request;
  assert.equal(request.url, "https://app.example/api?token=x");
  assert.deepEqual(request.headers, { Cookie: CDP_SCRUBBED, Authorization: CDP_SCRUBBED, Accept: "*/*" });
  // Past the depth limit a subtree is replaced whole, whatever it holds.
  let deep: Record<string, unknown> = { value: "kept?" };
  for (let level = 0; level < CDP_SCRUB_MAX_DEPTH + 2; level++) deep = { next: deep };
  let cursor = scrubCdpPayload(deep) as Record<string, unknown> | string;
  let depth = 0;
  while (typeof cursor === "object" && cursor !== null) {
    cursor = cursor["next"] as Record<string, unknown> | string;
    depth++;
  }
  assert.equal(cursor, CDP_SCRUBBED);
  // Objects at depths 0..6 are kept; the one at depth 7 is replaced.
  assert.equal(depth, CDP_SCRUB_MAX_DEPTH + 1);
});

test("B-1: the scrub is cycle safe, keeps shared subtrees and leaves its input untouched", () => {
  const shared = { Accept: "text/html" };
  const cyclic: Record<string, unknown> = { a: { headers: shared }, b: { headers: shared } };
  cyclic["self"] = cyclic;
  const scrubbed = scrubCdpPayload(cyclic) as Record<string, unknown>;
  assert.equal(scrubbed["self"], CDP_SCRUBBED);
  assert.deepEqual(scrubbed["a"], { headers: { Accept: "text/html" } });
  assert.deepEqual(scrubbed["b"], { headers: { Accept: "text/html" } });
  const input = nestedNetworkPayload();
  const before = JSON.stringify(input);
  scrubCdpPayload(input);
  assert.equal(JSON.stringify(input), before);
});

test("B-1: a payload wider than the budget collapses into one marker instead of walking every item", () => {
  const wide = { requestId: "R1", items: Array.from({ length: CDP_SCRUB_MAX_NODES + 10_000 }, (_, at) => ({ at })) };
  const scrubbed = scrubCdpPayload(wide) as { requestId: string; items: unknown[] };
  assert.equal(scrubbed.requestId, "R1");
  assert.ok(scrubbed.items.length < CDP_SCRUB_MAX_NODES, String(scrubbed.items.length));
  assert.equal(scrubbed.items.at(-1), CDP_SCRUBBED);
});

test("B4: scrubs x-api-key, auth/session/csrf token headers, and sec-websocket-protocol", () => {
  const payload = {
    requestId: "R-B4",
    request: {
      headers: {
        "X-Api-Key": "secret-api-key-val",
        "api-key": "secret-api-key-2",
        "X-Auth-Token": "secret-auth-tok",
        "X-Access-Token": "secret-access-tok",
        "X-CSRF-Token": "secret-csrf-tok",
        "X-XSRF-Token": "secret-xsrf-tok",
        "X-Session-Token": "secret-sess-tok",
        "Sec-WebSocket-Protocol": "bearer.eyJhbGciOiJIUzI1NiJ9.payload.sig",
        Accept: "application/json",
      },
    },
    response: {
      headers: {
        "sec-websocket-protocol": "token-in-ws-subprotocol",
        "content-type": "application/json",
      },
    },
  };
  const scrubbed = scrubCdpPayload(payload) as {
    request: { headers: Record<string, string> };
    response: { headers: Record<string, string> };
  };
  const raw = JSON.stringify(scrubbed);
  for (const leak of [
    "secret-api-key-val",
    "secret-api-key-2",
    "secret-auth-tok",
    "secret-access-tok",
    "secret-csrf-tok",
    "secret-xsrf-tok",
    "secret-sess-tok",
    "eyJhbGciOiJIUzI1NiJ9",
    "token-in-ws-subprotocol",
  ]) {
    assert.ok(!raw.includes(leak), `expected ${leak} to be scrubbed: ${raw}`);
  }
  assert.equal(scrubbed.request.headers["X-Api-Key"], CDP_SCRUBBED);
  assert.equal(scrubbed.request.headers["Sec-WebSocket-Protocol"], CDP_SCRUBBED);
  assert.equal(scrubbed.request.headers["Accept"], "application/json");
  assert.equal(scrubbed.response.headers["sec-websocket-protocol"], CDP_SCRUBBED);
  assert.equal(scrubbed.response.headers["content-type"], "application/json");
});


