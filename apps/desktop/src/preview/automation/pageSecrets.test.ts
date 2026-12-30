import { CDP_SCRUB_MAX_DEPTH, CDP_SCRUB_MAX_NODES, CDP_SCRUBBED, scrubCdpPayload } from "./cdpPayloadScrub.ts";
import { COOKIE, nestedNetworkPayload } from "./testing/nestedCdpNetworkPayload.ts";
import assert from "node:assert/strict";
import { describe, it, test } from "node:test";
import { expandRedactedCookies, shouldRedactCookie } from "./cookieEligibility.ts";
import { dottedPattern, MASKED_VALUE, maskSecrets, protectedNumbers, redactValue } from "./pageSecrets.ts";

function maskFor(...values: string[]) {
  const pattern = dottedPattern(values);
  assert.ok(pattern !== undefined);
  return maskSecrets(pattern, []);
}

test("BD-216: dottedPattern never compiles global substring regexes for <4-char non-digit strings like 'on'", () => {
  assert.equal(dottedPattern(["on"]), undefined);
  assert.equal(dottedPattern(["no", "en", "a"]), undefined);
  const short = maskFor("k7q");
  assert.equal(short("see k7q now"), `see ${MASKED_VALUE} now`);
  assert.equal(short("prefixk7qsuffix"), "prefixk7qsuffix");
  const mixed = maskFor("on", "hunter2");
  const prose = "Documentation Toggle strong style Like this one! Selection Diamond utm_content";
  assert.equal(mixed(prose), prose);
  assert.equal(mixed("prefixhunter2suffix"), `prefix${MASKED_VALUE}suffix`);
});

test("BD-216: dottedPattern uses word boundaries for short numeric OTP/PINs", () => {
  const mask = maskFor("987", "7788", "481516");
  assert.equal(mask("cvc 987, pin: 7788, code=481516"), `cvc ${MASKED_VALUE}, pin: ${MASKED_VALUE}, code=${MASKED_VALUE}`);
  assert.equal(mask("order19870 ref977881 id9948151600"), "order19870 ref977881 id9948151600");
});

test("BD-216: redactValue redacts string and numeric values only and never corrupts JSON object keys", () => {
  const mask = (text: string) => text.replaceAll("on", MASKED_VALUE).replaceAll("hunter2", MASKED_VALUE);
  const input = { fcInfo: {
    buttons: ["next", "hunter2"], calTitle: "Toggle strong", eventCount: 481516, section: { option: "secret hunter2" },
  } };
  assert.deepEqual(redactValue(input, mask, protectedNumbers(["481516"])), { fcInfo: {
    buttons: ["next", MASKED_VALUE], calTitle: `Toggle str${MASKED_VALUE}g`, eventCount: MASKED_VALUE, section: { option: `secret ${MASKED_VALUE}` },
  } });
});

describe("Wave 19: cookie eligibility hostname entropy bound", () => {
  function checkHosts(values: string[], redacted: boolean) {
    const names = redacted ? ["site_host", "site-domain", "referrer", "market", "_ga"] : ["site_host", "referrer"];
    for (const value of values) {
      for (const name of names) {
        for (const httpOnly of [true, false]) {
          assert.equal(shouldRedactCookie({ name, value, httpOnly }), redacted, `${name}=${value} httpOnly=${httpOnly}`);
        }
      }
      const composite = { name: "ui_prefs", value: "theme=dark&site_host=" + value, httpOnly: false };
      assert.equal(shouldRedactCookie(composite), redacted, composite.value);
      if (redacted) assert.ok(expandRedactedCookies([composite]).some(({ cookie }) => cookie.value === value), value);
    }
  }
  it("redacts high-entropy tokens disguised as hostnames under UI and analytics cookie names", () => {
    checkHosts([
      "a8f3k2j9x7q1m5n4b6v8c0z2.com", "k9x2m7q4w8z1.example", "3f9a1c7e5b2d8f04.io",
      "www.9d8c7b6a5f4e3d2c1b0a.net", "z0y9x8w7v6u5t4s3.r2q1p0.org", "a8f3.k2j9.x7q1.m5n4.com",
      "qxzkvbnmwrtplkjhgfds.com", "https://a8f3k2j9x7q1m5n4b6v8.com", "https://k9x2m7q4w8z1p6.example.com:8443",
      "tok-4f9a2c-7e1b3d-9a8f6e.dev", "qwertyuiopasdfgh.com", "https://qwertyuiopasdfgh.com:443", "www.zxcvbnmasdfghjklqw.io",
    ], true);
  });
  it("keeps real hostnames and origins public under UI cookie names", () => {
    checkHosts([
      "example.com", "www.example.com", "developer.mozilla.org", "en.wikipedia.org", "news.ycombinator.com",
      "shop.example.co.uk", "s3-us-west-2.amazonaws.com", "cdn77.net", "my-shop.example", "web2.example",
      "https://www.amazon.com", "https://shop.example.com:8443", "internationalization.example",
      "electroencephalograph.org", "stackoverflow.com", "en.m.wikipedia.org",
    ], false);
  });
});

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
  const headers = { Accept: "text/html" };
  const cyclic: Record<string, unknown> = { a: { headers }, b: { headers } };
  cyclic.self = cyclic;
  const kept = { headers: { Accept: "text/html" } };
  assert.deepEqual(scrubCdpPayload(cyclic), { a: kept, b: kept, self: CDP_SCRUBBED });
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
      headers: { "sec-websocket-protocol": "token-in-ws-subprotocol", "content-type": "application/json" },
    },
  };
  const { Accept, ...credentials } = payload.request.headers;
  const subprotocol = payload.response.headers["sec-websocket-protocol"];
  const result = scrubCdpPayload(payload);
  const raw = JSON.stringify(result);
  for (const leak of [...Object.values(credentials), "eyJhbGciOiJIUzI1NiJ9", subprotocol]) assert.ok(!raw.includes(leak), leak);
  const masked = Object.fromEntries(Object.keys(credentials).map((key) => [key, CDP_SCRUBBED]));
  assert.deepEqual(result, {
    requestId: "R-B4", request: { headers: { ...masked, Accept } },
    response: { headers: { "sec-websocket-protocol": CDP_SCRUBBED, "content-type": "application/json" } },
  });
});
