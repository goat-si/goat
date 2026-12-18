import { describe, expect, it } from "vitest";
import { UrlGuard } from "../urlGuard.ts";
import {
  validateExtensionWsOrigin,
  validateLoopbackWsHost,
  validateLoopbackWsUrl,
  validateWsBridgeUpgradeRequest,
} from "../wsBridgeAuth.ts";

const REGISTERED_EXT_ID = "abcdefghijklmnopabcdefghijklmnop";
const UNREGISTERED_EXT_ID = "ponmlkjihgfedcbaponmlkjihgfedcba";

describe("G2-EXT-4 P0: Linked personal browser SSRF defense", () => {
  it("blocks RFC1918, loopback, link-local, IPv6-mapped IPv4 (::ffff:), NAT64 (64:ff9b::/96), ULA (fc00::/7), .local, .ts.net, and single-label hostnames", () => {
    const guard = new UrlGuard();
    const blockedUrls = [
      // RFC1918 & loopback & link-local
      "http://10.0.0.1/",
      "http://172.16.0.1/",
      "http://172.31.255.254/",
      "http://192.168.0.1/",
      "http://127.0.0.1/",
      "http://[::1]:8080/",
      "http://169.254.169.254/latest/meta-data/",
      "http://[fe80::1]/",
      // IPv6-mapped IPv4 (both private and public embedded IPv4 must be blocked fail-closed)
      "http://[::ffff:127.0.0.1]/",
      "http://[::ffff:10.0.0.1]/",
      "http://[::ffff:8.8.8.8]/",
      "http://[::ffff:7f00:1]/",
      "http://[0:0:0:0:0:ffff:808:808]/",
      // NAT64 64:ff9b::/96 (both private and public embedded IPv4 must be blocked fail-closed)
      "http://[64:ff9b::127.0.0.1]/",
      "http://[64:ff9b::10.0.0.1]/",
      "http://[64:ff9b::169.254.169.254]/",
      "http://[64:ff9b::8.8.8.8]/",
      "http://[64:ff9b::808:808]/",
      // ULA fc00::/7
      "http://[fc00::1]/",
      "http://[fd12:3456:789a::1]/",
      // .local (mDNS) and .ts.net (Tailscale MagicDNS)
      "http://printer.local/",
      "https://my-macbook.local:8443/api",
      "http://sub.device.local/",
      "https://nas.tail1234.ts.net/",
      "http://box.ts.net:9000/",
      // Single-label internal hostnames
      "http://intranet/",
      "https://router/admin",
      "http://redis:6379/",
      "http://kubernetes/api",
      "http://metadata/",
    ];

    for (const url of blockedUrls) {
      const decision = guard.checkUrl(url);
      expect(decision.allowed, `expected SSRF block for ${url}`).toBe(false);
    }

    // Normal public domains remain allowed
    expect(guard.checkUrl("https://example.com/path").allowed).toBe(true);
    expect(guard.checkUrl("https://docs.goat.si/").allowed).toBe(true);
  });

  it("fails closed on malformed URLs, unparseable hosts, and obfuscated encodings", () => {
    const guard = new UrlGuard();
    const malformed = [
      "",
      "   ",
      "not-a-url",
      "http://",
      "https:///",
      "http://[unclosed",
      "http://[::1::2]/",
      "http://0x7f000001/",
      "http://0177.0.0.1/",
      "http://2130706433/",
      "http://127.1/",
      "http://user:pass@example.com/",
      "http://example.com\t/path",
      "http://example.com\r\n/path",
      "http://exa%6dple.com/",
      "http://[fe80::1%25eth0]/",
      "http://.example.com/",
      "http://example.com./",
      "http://a..b.com/",
      "http://127\u30020\u30020\u30021/",
      "http://local\uff0ehost/",
    ];

    for (const url of malformed) {
      expect(guard.checkUrl(url).allowed, `expected fail-closed for ${JSON.stringify(url)}`).toBe(false);
    }
  });
});

describe("G2-EXT-4 P0: Extension-side WS bridge Host/Origin/Extension-ID allowlist", () => {
  it("enforces strict loopback Host authority validation", () => {
    expect(validateLoopbackWsHost("127.0.0.1:9222", 9222).ok).toBe(true);
    expect(validateLoopbackWsHost("[::1]:9222", 9222).ok).toBe(true);
    expect(validateLoopbackWsHost("localhost:9222", 9222).ok).toBe(true);
    expect(validateLoopbackWsHost("127.0.0.1:9222").ok).toBe(true);

    const badHosts = [
      "",
      "   ",
      "evil.com:9222",
      "127.0.0.2:9222",
      "0.0.0.0:9222",
      "evil.localhost:9222",
      "localhost.evil.com:9222",
      "localhost.:9222",
      "[::ffff:127.0.0.1]:9222",
      "0x7f000001:9222",
      "127.0.0.1:9222, evil.com:9222",
      "127.0.0.1:09222",
      "127.0.0.1:99999",
      "user@127.0.0.1:9222",
      "127.0.0.1:9222/ws",
      "127.0.0.1:9222\r\nX-Injected: 1",
    ];
    for (const host of badHosts) {
      const res = validateLoopbackWsHost(host, 9222);
      expect(res.ok, `expected Host rejection for ${JSON.stringify(host)}`).toBe(false);
      if (!res.ok) {
        expect(res.status).toBe(403);
      }
    }

    // Port mismatch must reject
    const wrongPort = validateLoopbackWsHost("127.0.0.1:9223", 9222);
    expect(wrongPort.ok).toBe(false);
  });

  it("rejects non-extension Origins with 403 and enforces registered extension ID allowlist", () => {
    const allowed = new Set([REGISTERED_EXT_ID]);

    const okRes = validateExtensionWsOrigin(`chrome-extension://${REGISTERED_EXT_ID}`, allowed);
    expect(okRes).toEqual({
      ok: true,
      extensionId: REGISTERED_EXT_ID,
      origin: `chrome-extension://${REGISTERED_EXT_ID}`,
    });

    const forbiddenOrigins = [
      undefined,
      "",
      "null",
      "http://127.0.0.1:3000",
      "http://localhost:3000",
      "https://evil.example",
      "chrome://settings",
      "file://",
      "ws://127.0.0.1:9222",
      `chrome-extension://${REGISTERED_EXT_ID}/`,
      `chrome-extension://${REGISTERED_EXT_ID}/popup.html`,
      `chrome-extension://${REGISTERED_EXT_ID.toUpperCase()}`,
      "chrome-extension://short",
      "chrome-extension://zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
      `chrome-extension://${UNREGISTERED_EXT_ID}`,
    ];

    for (const origin of forbiddenOrigins) {
      const res = validateExtensionWsOrigin(origin, allowed);
      expect(res.ok, `expected 403 for Origin ${JSON.stringify(origin)}`).toBe(false);
      if (!res.ok) {
        expect(res.status).toBe(403);
      }
    }

    // Empty allowlist always fails closed
    const emptyAllowlist = validateExtensionWsOrigin(`chrome-extension://${REGISTERED_EXT_ID}`, new Set());
    expect(emptyAllowlist.ok).toBe(false);
    if (!emptyAllowlist.ok) {
      expect(emptyAllowlist.status).toBe(403);
    }
  });

  it("validates full WS upgrade request and outbound loopback WS URLs", () => {
    const allowed = new Set([REGISTERED_EXT_ID]);
    expect(
      validateWsBridgeUpgradeRequest({
        host: "127.0.0.1:9444",
        origin: `chrome-extension://${REGISTERED_EXT_ID}`,
        expectedPort: 9444,
        allowedExtensionIds: allowed,
      }).ok,
    ).toBe(true);

    const badOriginUpgrade = validateWsBridgeUpgradeRequest({
      host: "127.0.0.1:9444",
      origin: "https://attacker.example",
      expectedPort: 9444,
      allowedExtensionIds: allowed,
    });
    expect(badOriginUpgrade.ok).toBe(false);
    if (!badOriginUpgrade.ok) expect(badOriginUpgrade.status).toBe(403);

    const badHostUpgrade = validateWsBridgeUpgradeRequest({
      host: "attacker.example:9444",
      origin: `chrome-extension://${REGISTERED_EXT_ID}`,
      expectedPort: 9444,
      allowedExtensionIds: allowed,
    });
    expect(badHostUpgrade.ok).toBe(false);
    if (!badHostUpgrade.ok) expect(badHostUpgrade.status).toBe(403);

    expect(validateLoopbackWsUrl("ws://127.0.0.1:9444/bridge").ok).toBe(true);
    expect(validateLoopbackWsUrl("ws://[::1]:9444/bridge").ok).toBe(true);
    expect(validateLoopbackWsUrl("ws://localhost:9444/bridge").ok).toBe(true);
    expect(validateLoopbackWsUrl("wss://evil.example/bridge").ok).toBe(false);
    expect(validateLoopbackWsUrl("ws://192.168.1.5:9444/bridge").ok).toBe(false);
    expect(validateLoopbackWsUrl("ws://user@127.0.0.1:9444/bridge").ok).toBe(false);
    expect(validateLoopbackWsUrl("http://127.0.0.1:9444/bridge").ok).toBe(false);
  });
});
