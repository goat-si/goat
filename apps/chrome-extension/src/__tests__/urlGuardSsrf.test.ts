import { describe, expect, it } from "vitest";
import { UrlGuard } from "../urlGuard.ts";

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
