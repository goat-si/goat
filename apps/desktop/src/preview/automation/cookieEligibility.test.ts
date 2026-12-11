import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { expandRedactedCookies, shouldRedactCookie } from "./cookieEligibility.ts";

// Wave 19: a hostname-shaped value is public metadata only when its labels read like a real host.
// An opaque token dressed as `<random>.com` under a UI/analytics cookie name stays redacted.
const OPAQUE_HOST_VALUES = [
  "a8f3k2j9x7q1m5n4b6v8c0z2.com",
  "k9x2m7q4w8z1.example",
  "3f9a1c7e5b2d8f04.io",
  "www.9d8c7b6a5f4e3d2c1b0a.net",
  "z0y9x8w7v6u5t4s3.r2q1p0.org",
  "a8f3.k2j9.x7q1.m5n4.com",
  "qxzkvbnmwrtplkjhgfds.com",
  "https://a8f3k2j9x7q1m5n4b6v8.com",
  "https://k9x2m7q4w8z1p6.example.com:8443",
  "tok-4f9a2c-7e1b3d-9a8f6e.dev",
  "qwertyuiopasdfgh.com",
  "https://qwertyuiopasdfgh.com:443",
  "www.zxcvbnmasdfghjklqw.io",
];

const PUBLIC_HOST_VALUES = [
  "example.com",
  "www.example.com",
  "developer.mozilla.org",
  "en.wikipedia.org",
  "news.ycombinator.com",
  "shop.example.co.uk",
  "s3-us-west-2.amazonaws.com",
  "cdn77.net",
  "my-shop.example",
  "web2.example",
  "https://www.amazon.com",
  "https://shop.example.com:8443",
  "internationalization.example",
  "electroencephalograph.org",
  "stackoverflow.com",
  "en.m.wikipedia.org",
];

describe("Wave 19: cookie eligibility hostname entropy bound", () => {
  it("redacts high-entropy tokens disguised as hostnames under UI and analytics cookie names", () => {
    const missed: string[] = [];
    for (const value of OPAQUE_HOST_VALUES) {
      for (const name of ["site_host", "site-domain", "referrer", "market", "_ga"]) {
        for (const httpOnly of [true, false]) {
          if (!shouldRedactCookie({ name, value, httpOnly })) missed.push(name + "=" + value + " httpOnly=" + httpOnly);
        }
      }
      // Inside a structured preference cookie the disguised segment is still extracted and masked.
      const composite = { name: "ui_prefs", value: "theme=dark&site_host=" + value, httpOnly: false };
      if (!shouldRedactCookie(composite)) missed.push("ui_prefs segment " + value);
      const expanded = expandRedactedCookies([composite]).map((entry) => entry.cookie.value);
      if (!expanded.includes(value)) missed.push("ui_prefs expansion " + value);
    }
    assert.deepEqual(missed, []);
  });

  it("keeps real hostnames and origins public under UI cookie names", () => {
    const refused: string[] = [];
    for (const value of PUBLIC_HOST_VALUES) {
      for (const name of ["site_host", "referrer"]) {
        for (const httpOnly of [true, false]) {
          if (shouldRedactCookie({ name, value, httpOnly })) refused.push(name + "=" + value + " httpOnly=" + httpOnly);
        }
      }
      if (shouldRedactCookie({ name: "ui_prefs", value: "theme=dark&site_host=" + value, httpOnly: false })) {
        refused.push("ui_prefs segment " + value);
      }
    }
    assert.deepEqual(refused, []);
  });
});
