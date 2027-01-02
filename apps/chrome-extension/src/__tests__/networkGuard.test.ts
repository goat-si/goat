import { describe, expect, it, vi } from "vitest";
import { NetworkNavigationGuard, type NetworkViolation } from "../networkGuard.ts";
import { classifyIpAddress, UrlGuard } from "../urlGuard.ts";
import { makeDebuggerHarness, makeTab } from "./testHelpers.ts";

describe("urlGuard: fail-closed self-origin, metadata/SSRF, IPv6 128-bit, obfuscation, and local/VPN support", () => {
  it("allows user-reachable localhost/RFC1918/CGNAT/ULA/VPN sites while blocking metadata, unspecified/multicast/transition IPv6, and GOAT self-origins", () => {
    const guard = new UrlGuard();
    const allowedLocalAndVpnUrls = [
      "http://localhost/",
      "http://localhost:3000/api",
      "http://app.localhost:8080/",
      "http://127.0.0.1/",
      "http://127.255.255.254:9000/",
      "http://10.0.0.1/",
      "http://172.16.0.1/",
      "http://172.31.255.254/",
      "http://192.168.1.1/",
      "http://100.64.0.1/",
      "http://[::1]:3000/",
      "http://[0:0:0:0:0:0:0:1]/",
      "http://[fc00::1]/",
      "https://example.com/docs",
      "http://172.32.0.1/",
      "http://100.128.0.1/",
    ];
    for (const url of allowedLocalAndVpnUrls) {
      expect(guard.checkUrl(url).allowed, `expected allowed: ${url}`).toBe(true);
    }

    const blockedUrls = [
      "http://0.0.0.0/",
      "http://100.100.100.200/latest/meta-data/",
      "http://169.254.169.254/latest/meta-data/",
      "http://metadata.google.internal/",
      "http://metadata.azure.internal/",
      "http://224.0.0.1/",
      "http://240.0.0.1/",
      "http://[::]/",
      "http://[fd00:ec2::254]/",
      "http://[fe80::1]/",
      "http://[ff02::1]/",
      "http://[::ffff:127.0.0.1]/",
      "http://[::ffff:10.0.0.5]/",
      "http://[::ffff:192.168.1.5]/",
      "http://[::ffff:169.254.169.254]/",
      "http://[::ffff:0:127.0.0.1]/",
      "http://[::127.0.0.1]/",
      "http://[64:ff9b::169.254.169.254]/",
      "http://[64:ff9b::10.0.0.1]/",
      "http://[2002:7f00:0001::]/",
      "http://[2002:a9fe:a9fe::]/",
      // Teredo wrapping 127.0.0.1 (~0x7f00 = 0x80ff, ~0x0001 = 0xfffe)
      "http://[2001:0000:4136:e378:8000:63bf:80ff:fffe]/",
      // GOAT control UI self-origins (hosted + local control/bridge ports)
      "https://app.trygoat.ai/",
      "https://nightly.app.trygoat.ai/threads",
      "https://app.goat.si/",
      "http://127.0.0.1:3873/",
      "http://localhost:3874/",
      "http://[::1]:3875/",
      "http://localhost:5733/",
      "http://127.0.0.1:17831/",
    ];
    for (const url of blockedUrls) {
      expect(guard.checkUrl(url), `expected blocked: ${url}`).toMatchObject({
        allowed: false,
        code: "blocked_host",
        nothingSent: true,
      });
    }
  });

  it("rejects raw-authority obfuscated IPv4, userinfo @, IPv6 zone IDs, and percent-encoded hosts BEFORE URL normalization", () => {
    const guard = new UrlGuard();
    guard.setAllowlistedPrivateHosts(["127.0.0.1", "localhost"]);
    const obfuscated = [
      "http://0177.0.0.1/",
      "http://0x7f.0.0.1/",
      "http://0x7f000001/",
      "http://2130706433/",
      "http://127.1/",
      "http://10.1/",
      "http://@example.com/",
      "http://user:pass@example.com/",
      "http://exa%6dple.com/",
      "http://[fe80::1%25en0]/",
      "http://example..com/",
      "http://.example.com/",
      "http://example.com./",
    ];
    for (const url of obfuscated) {
      expect(guard.checkUrl(url), `expected obfuscation rejection: ${url}`).toMatchObject({
        allowed: false,
        nothingSent: true,
      });
    }
  });

  it("blocks Firefox/Safari extension schemes and percent-encoded / subdomain extension stores", () => {
    const guard = new UrlGuard();
    for (const url of [
      "moz-extension://uuid-123/background.html",
      "safari-extension://com.example.ext/index.html",
      "safari-web-extension://uuid-456/popup.html",
      "https://addons.mozilla.org/en-US/firefox/",
      "https://sub.addons.mozilla.org/addon/x",
      "https://addons.opera.com/en/extensions/",
      "https://chrome.google.com/%77ebstore/detail/abc",
      "https://chrome.google.com/%zz/bad",
    ]) {
      expect(guard.checkUrl(url), `expected restricted_url: ${url}`).toMatchObject({
        allowed: false,
        code: "restricted_url",
        nothingSent: true,
      });
    }
  });

  it("enforces blockedHosts precedence, never-allowlistable metadata IPs, and never-allowlistable GOAT self-origins", () => {
    const guard = new UrlGuard();
    // Metadata/link-local and GOAT self-origins are silently dropped from allowlist and remain permanently blocked.
    guard.setAllowlistedPrivateHosts([
      "127.0.0.1:3000",
      "10.0.0.5",
      "169.254.169.254",
      "100.100.100.200",
      "metadata.google.internal",
      "[fe80::1]",
      "[fd00:ec2::254]",
      "app.trygoat.ai",
      "127.0.0.1:3873",
    ]);

    expect(guard.checkUrl("http://127.0.0.1:3000/app").allowed).toBe(true);
    expect(guard.checkUrl("http://127.0.0.1:4000/app").allowed).toBe(true);
    expect(guard.checkUrl("http://10.0.0.5/").allowed).toBe(true);
    expect(guard.checkUrl("http://169.254.169.254/").allowed).toBe(false);
    expect(guard.checkUrl("http://100.100.100.200/").allowed).toBe(false);
    expect(guard.checkUrl("http://metadata.google.internal/").allowed).toBe(false);
    expect(guard.checkUrl("http://[fe80::1]/").allowed).toBe(false);
    expect(guard.checkUrl("http://[fd00:ec2::254]/").allowed).toBe(false);
    expect(guard.checkUrl("https://app.trygoat.ai/").allowed).toBe(false);
    expect(guard.checkUrl("http://127.0.0.1:3873/").allowed).toBe(false);

    // Explicit blockedHosts ALWAYS overrides user-reachable local/VPN allowance and allowlistedPrivateHosts
    guard.setBlockedHosts(["127.0.0.1:3000", "10.0.0.50"]);
    expect(guard.checkUrl("http://127.0.0.1:3000/app")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
    expect(guard.checkUrl("http://10.0.0.50/")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });
  });

  it("blocks a port of GOAT itself on every host name, and never allowlists one", () => {
    const guard = new UrlGuard();
    guard.setAllowlistedPrivateHosts(["localhost", ":4773"]);
    expect(guard.getAllowlistedPrivateHosts()).toEqual(["localhost"]);
    guard.setBlockedHosts([":4773"]);
    for (const url of ["http://localhost:4773/", "https://rebound.example:4773/x"]) {
      expect(guard.checkUrl(url)).toMatchObject({ allowed: false, code: "blocked_host" });
    }
    for (const url of ["http://localhost:3000/", "https://rebound.example/"]) {
      expect(guard.checkUrl(url).allowed).toBe(true);
    }
  });

  it("classifies bracketed and bare IPv6/IPv4 addresses identically", () => {
    expect(classifyIpAddress("[::1]")).toBe("private_or_loopback");
    expect(classifyIpAddress("0:0:0:0:0:0:0:1")).toBe("private_or_loopback");
    expect(classifyIpAddress("[fd00:ec2::254]")).toBe("metadata_or_link_local");
    expect(classifyIpAddress("93.184.216.34")).toBe("public");
    expect(classifyIpAddress("2606:2800:220:1:248:1893:25c8:1946")).toBe("public");
  });
});

describe("networkGuard: webRequest / navigation / CDP DNS-rebinding & redirect defense", () => {
  it("detects DNS rebinding even when 127.0.0.1 is allowlisted, quarantines the public host, and detaches", () => {
    const guard = new UrlGuard();
    // User allowlisted 127.0.0.1 directly, NOT evil-rebind.example!
    guard.setAllowlistedPrivateHosts(["127.0.0.1"]);
    const violations: NetworkViolation[] = [];
    const onQuarantineUpdated = vi.fn();
    const netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: (tabId) => tabId === 42,
      onViolation: (v) => violations.push(v),
      onQuarantineUpdated,
    });

    // Normal CDN public-IP-A -> public-IP-B rotation is allowed
    expect(
      netGuard.inspectResolvedIp(42, "https://cdn.example/a", "93.184.216.34", "web_request_response"),
    ).toBeNull();
    expect(
      netGuard.inspectResolvedIp(42, "https://cdn.example/b", "1.1.1.1", "web_request_response"),
    ).toBeNull();

    // Public hostname resolves to 127.0.0.1 -> DNS rebinding blocked & quarantined!
    const v = netGuard.inspectResolvedIp(
      42,
      "https://evil-rebind.example/steal",
      "127.0.0.1",
      "web_request_response",
    );
    expect(v).toMatchObject({
      tabId: 42,
      hostname: "evil-rebind.example",
      resolvedIp: "127.0.0.1",
      reason: "dns_rebinding_detected",
    });
    expect(guard.isHostQuarantined("evil-rebind.example")).toBe(true);
    expect(onQuarantineUpdated).toHaveBeenCalledTimes(1);

    // Subsequent URL check to quarantined hostname fails closed immediately
    expect(guard.checkUrl("https://evil-rebind.example/next")).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });

    // Quarantine persists across simulated SW restart via rehydrateQuarantinedHosts
    const guard2 = new UrlGuard();
    guard2.rehydrateQuarantinedHosts(guard.getQuarantinedHosts());
    expect(guard2.checkUrl("https://evil-rebind.example/after-restart").allowed).toBe(false);
  });

  it("cancels blocked webRequest on tracked tabs, blocks redirect chains, and ignores untracked tabs", () => {
    const guard = new UrlGuard();
    const violations: NetworkViolation[] = [];
    const netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: (tabId) => tabId === 7,
      onViolation: (v) => violations.push(v),
    });

    // Untracked tab & tabId -1 are ignored
    expect(
      netGuard.handleWebRequestBefore({
        requestId: "r0",
        tabId: -1,
        url: "http://192.168.1.1/admin",
      }),
    ).toBeUndefined();
    expect(
      netGuard.handleWebRequestBefore({
        requestId: "r1",
        tabId: 99,
        url: "http://192.168.1.1/admin",
      }),
    ).toBeUndefined();
    expect(violations).toHaveLength(0);

    // Tracked tab hitting RFC1918 works seamlessly on user-connected browsers, while GOAT self-origin is cancelled
    expect(
      netGuard.handleWebRequestBefore({
        requestId: "r2-local",
        tabId: 7,
        url: "http://192.168.1.1/admin",
      }),
    ).toBeUndefined();
    expect(
      netGuard.handleWebRequestBefore({
        requestId: "r2",
        tabId: 7,
        url: "http://127.0.0.1:3873/api/threads",
      }),
    ).toEqual({ cancel: true });
    expect(violations).toHaveLength(1);

    // Redirect hop from public URL to cloud metadata is caught
    netGuard.handleWebRequestRedirect({
      requestId: "r3",
      tabId: 7,
      url: "https://public.example/go",
      redirectUrl: "http://169.254.169.254/latest/meta-data/",
      ip: "93.184.216.34",
    });
    expect(violations[1]).toMatchObject({
      reason: "blocked_redirect",
      url: "http://169.254.169.254/latest/meta-data/",
    });

    // Empty remoteIPAddress (cache hit) on public URL does not false-fail
    expect(
      netGuard.inspectResolvedIp(7, "https://public.example/cached", "", "cdp_network"),
    ).toBeNull();
  });

  it("wires CDP Network.responseReceived & redirectResponse into DebuggerManager without flooding Native Messaging", async () => {
    let netGuard!: NetworkNavigationGuard;
    const { dbg, urlGuard: guard, events, sent, detachSpy } = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://public-rebind.example/")]]),
      onCdpNetworkInspect: (tabId, method, params) => netGuard.handleCdpEvent(tabId, method, params) !== null,
    });

    let detachPromise: Promise<void> | null = null;
    netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: (tabId) => dbg.isAttached(tabId),
      onViolation: (v) => {
        detachPromise = dbg.detachTab(v.tabId);
      },
    });

    await dbg.attachTab(10);
    expect(sent.map(({ method }) => method)).toContain("Network.enable");

    // Normal public Network.responseReceived is inspected locally and NOT forwarded (zero frame flood)
    dbg.handleDebuggerEvent({ tabId: 10 }, "Network.responseReceived", {
      response: { url: "https://public-rebind.example/", remoteIPAddress: "93.184.216.34" },
    });
    expect(events.filter((method) => method.startsWith("Network."))).toHaveLength(0);

    // Attaching a child OOPIF arms zero-buffer Network.enable + Page.enable on the child session
    dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "child-oopif-1",
      targetInfo: { targetId: "t-child", type: "iframe", url: "https://cdn.example/frame" },
    });
    expect(sent.filter(({ method }) => method === "Network.enable").length).toBeGreaterThanOrEqual(2);

    // DNS rebinding via CDP redirectResponse to bracketed [::1] quarantines & detaches!
    dbg.handleDebuggerEvent({ tabId: 10 }, "Network.requestWillBeSent", {
      request: { url: "https://public-rebind.example/step2" },
      redirectResponse: {
        url: "https://public-rebind.example/step1",
        remoteIPAddress: "[::1]",
      },
    });
    expect(detachPromise).not.toBeNull();
    await detachPromise;

    expect(guard.isHostQuarantined("public-rebind.example")).toBe(true);
    expect(detachSpy).toHaveBeenCalledWith({ tabId: 10 });
  });

  it("blocks embedded control chars, non-:// delimiters, IDNA fullwidth IPv4, malformed IPv6, and enforces quarantine over allowlist", () => {
    const guard = new UrlGuard();
    guard.setAllowlistedPrivateHosts(["127.0.0.1", "localhost", "dev.example"]);

    // Embedded \r/\n/\t, non-:// delimiters, fullwidth digits & ideographic dots must all fail closed
    const bypassUrls = [
      "http://0177.0.0.1/\na",
      "http://user:pass@example.com/a\nb",
      "http://exa%6dple.com/a\nb",
      "http://example.com./a\nb",
      "http://example..com/a\nb",
      "http:\\\\0177.0.0.1/",
      "http:0177.0.0.1/",
      "http:/\\user:pass@example.com/",
      "http:user:pass@example.com/",
      "ht\ttp://user:pass@example.com/",
      "http:/\t/0177.0.0.1/",
      "http://０１７７.０.０.１/",
      "http://0177。0。0。1/",
      "http://127。1/",
      "http://０x7f000001/",
      "http://example。com。/",
      "http://[fec0::1]/",
    ];
    for (const url of bypassUrls) {
      expect(guard.checkUrl(url).allowed, `expected blocked: ${JSON.stringify(url)}`).toBe(false);
    }

    // Embedded IPv4 before :: is invalid (returns null -> fail-closed)
    expect(classifyIpAddress("127.0.0.1::1")).toBeNull();
    // Deprecated site-local fec0::/10 is private_or_loopback
    expect(classifyIpAddress("fec0::1")).toBe("private_or_loopback");
    // Exact allowlist entry "dev.example" does not allow subdomains without explicit "*."
    expect(guard.isRequestHostAllowlistedForPrivate("dev.example", "443")).toBe(true);
    expect(guard.isRequestHostAllowlistedForPrivate("sub.dev.example", "443")).toBe(false);

    // If an allowlisted host resolves to cloud metadata, it is quarantined and subsequent private IP fails
    const violations: NetworkViolation[] = [];
    const netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: () => true,
      onViolation: (v) => violations.push(v),
    });
    expect(
      netGuard.inspectResolvedIp(1, "https://dev.example/", "169.254.169.254", "cdp_network"),
    ).toMatchObject({ reason: "metadata_ip_blocked" });
    expect(guard.isHostQuarantined("dev.example")).toBe(true);
    expect(guard.isRequestHostAllowlistedForPrivate("dev.example", "443")).toBe(false);
    expect(
      netGuard.inspectResolvedIp(1, "https://dev.example/", "127.0.0.1", "cdp_network"),
    ).not.toBeNull();
  });

  it("does not false-detach on data:/blob: subresources, about:srcdoc subframes, or allowed file:// tabs, and stops event forwarding on blocked navigation", async () => {
    const guard = new UrlGuard();
    const violations: NetworkViolation[] = [];
    let fileSchemeAllowed = true;
    const netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: (tabId) => tabId === 5,
      onViolation: (v) => violations.push(v),
      isFileSchemeAllowed: () => fileSchemeAllowed,
    });

    // Normal subresource data:/blob: and subframe about:srcdoc do NOT trigger violations
    expect(
      netGuard.handleCdpEvent(5, "Network.requestWillBeSent", {
        type: "Image",
        request: { url: "data:image/svg+xml,<svg/>" },
      }),
    ).toBeNull();
    expect(
      netGuard.handleCdpEvent(5, "Network.responseReceived", {
        type: "Fetch",
        response: { url: "blob:https://example.com/1234", remoteIPAddress: "" },
      }),
    ).toBeNull();
    expect(
      netGuard.handleCdpEvent(5, "Page.frameNavigated", {
        frame: { id: "sub1", parentId: "main1", url: "about:srcdoc" },
      }),
    ).toBeNull();
    netGuard.handleWebNavigation({ tabId: 5, frameId: 2, url: "about:srcdoc" });
    expect(
      netGuard.handleCdpEvent(5, "Page.frameNavigated", {
        frame: { id: "main1", url: "file:///tmp/demo.html" },
      }),
    ).toBeNull();
    expect(violations).toHaveLength(0);

    // Top-level Document data: navigation and disallowed file:// still block!
    fileSchemeAllowed = false;
    expect(
      netGuard.handleCdpEvent(5, "Network.requestWillBeSent", {
        type: "Document",
        request: { url: "data:text/html,<h1>x</h1>" },
      }),
    ).not.toBeNull();
    expect(
      netGuard.handleCdpEvent(5, "Page.frameNavigated", {
        frame: { id: "main1", url: "file:///etc/passwd" },
      }),
    ).not.toBeNull();
  });
});
