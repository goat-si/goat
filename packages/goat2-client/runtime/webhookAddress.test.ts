import { describe, expect, it } from "vitest";

import { parsePublicWebhookBaseUrl, webhookAddress } from "./webhookAddress.ts";

const path = "/api/hooks/scheduled-task%3Ahook/token";
const endpoint = (url: string | null) => ({ path, url, hasSecret: false });

describe("webhookAddress", () => {
  it("builds a direct URL on the environment's address without GOAT Connect", () => {
    const result = webhookAddress(endpoint(null), "https://mac.tail1234.ts.net/");
    expect(result.address).toBe(`https://mac.tail1234.ts.net${path}`);
    expect(result.copyable).toBe(true);
    expect(result.note).toContain("Tailscale");
    expect(result.note).toContain("GOAT Connect (unavailable)");
    expect(result.note).not.toContain("T3 Connect"); // goat-rename: legacy
  });

  it("falls back to the path when the address is unknown", () => {
    expect(webhookAddress(endpoint(null), null)).toMatchObject({
      address: path,
      copyable: false,
      note: "Public URLs require GOAT Connect (unavailable).",
    });
  });
  it("returns a public endpoint URL without a note", () => {
    expect(webhookAddress(endpoint("https://example.com/hook"), null)).toEqual({
      address: "https://example.com/hook",
      copyable: true,
      note: null,
    });
  });
  it("warns when a loopback address only works on this computer", () => {
    const result = webhookAddress(endpoint(null), "http://127.0.0.1:8787");
    expect(result.address).toBe(`http://127.0.0.1:8787${path}`);
    expect(result.copyable).toBe(true);
    expect(result.note).toContain("Only this computer");
  });
  it("prefers a valid public base and keeps the endpoint id encoded", () => {
    const encoded = webhookAddress(
      { path: "/api/hooks/scheduled-task%3Ahook/token", url: null, hasSecret: false },
      "http://127.0.0.1:8787",
      undefined,
      "https://hooks.example.com",
    );
    expect(encoded).toEqual({
      address: "https://hooks.example.com/v1/hooks/token",
      copyable: true,
      note: null,
    });
    const kept = webhookAddress(
      { path: "/v1/hooks/scheduled-task%3Ahook", url: null, hasSecret: false },
      null,
      undefined,
      "https://hooks.example.com/base",
    );
    expect(kept.address).toBe("https://hooks.example.com/base/v1/hooks/scheduled-task%3Ahook");
    expect(kept.note).toBeNull();
    const withToken = webhookAddress(
      { path: "/v1/hooks/sched_1/url-token", url: null, hasSecret: false },
      null,
      undefined,
      "https://hooks.example.com",
    );
    expect(withToken.address).toBe("https://hooks.example.com/v1/hooks/sched_1/url-token");
  });

  it("ignores an invalid public base and keeps the endpoint url first", () => {
    const local = webhookAddress(endpoint(null), "http://127.0.0.1:8787", undefined, "http://hooks.example.com");
    expect(local.address).toBe("http://127.0.0.1:8787" + path);
    const bare = webhookAddress(endpoint(null), null, undefined, "https://hooks.example.com/");
    expect(bare.address).toBe(path);
    expect(bare.copyable).toBe(false);
    const explicit = webhookAddress(
      endpoint("https://example.com/hook"),
      null,
      undefined,
      "https://hooks.example.com",
    );
    expect(explicit).toEqual({ address: "https://example.com/hook", copyable: true, note: null });
  });
});

describe("parsePublicWebhookBaseUrl", () => {
  it("accepts an absolute https URL without userinfo, query, fragment, or trailing slash", () => {
    expect(parsePublicWebhookBaseUrl("https://hooks.example.com")).toBe("https://hooks.example.com");
    expect(parsePublicWebhookBaseUrl("https://hooks.example.com:8443")).toBe(
      "https://hooks.example.com:8443",
    );
    expect(parsePublicWebhookBaseUrl("https://hooks.example.com/base")).toBe(
      "https://hooks.example.com/base",
    );
    expect(parsePublicWebhookBaseUrl("https://[::1]")).toBe("https://[::1]");
  });

  it("rejects anything that is not a copyable public base", () => {
    for (const raw of [
      "",
      "  https://hooks.example.com",
      "http://hooks.example.com",
      "https://user:pw@hooks.example.com",
      "https://hooks.example.com/",
      "https://hooks.example.com/base/",
      "https://hooks.example.com?x=1",
      "https://hooks.example.com#frag",
      "hooks.example.com",
      "https:///missing-host",
    ]) {
      expect(parsePublicWebhookBaseUrl(raw)).toBeNull();
    }
  });
});
