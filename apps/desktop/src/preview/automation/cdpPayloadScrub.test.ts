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

