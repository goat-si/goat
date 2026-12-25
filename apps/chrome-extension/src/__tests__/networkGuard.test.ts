import { describe, expect, it, vi } from "vitest";
import { DebuggerManager } from "../debugger.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { NetworkNavigationGuard, type NetworkViolation } from "../networkGuard.ts";
import { classifyIpAddress, UrlGuard } from "../urlGuard.ts";

describe("urlGuard: fail-closed private-IP, IPv6 128-bit, obfuscation, and allowlist policy", () => {
  it("blocks all loopback, RFC1918, CGNAT, ULA, unspecified, multicast, and metadata IPs by default", () => {
    const guard = new UrlGuard();
    const blockedUrls = [
      "http://localhost/",
      "http://localhost:3000/api",
      "http://app.localhost:8080/",
      "http://127.0.0.1/",
      "http://127.255.255.254:9000/",
      "http://0.0.0.0/",
      "http://10.0.0.1/",
      "http://172.16.0.1/",
      "http://172.31.255.254/",
      "http://192.168.1.1/",
      "http://100.64.0.1/",
      "http://100.100.100.200/latest/meta-data/",
      "http://169.254.169.254/latest/meta-data/",
      "http://metadata.google.internal/",
      "http://224.0.0.1/",
      "http://240.0.0.1/",
      "http://[::1]:3000/",
      "http://[0:0:0:0:0:0:0:1]/",
      "http://[::]/",
      "http://[fc00::1]/",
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
    ];
    for (const url of blockedUrls) {
      expect(guard.checkUrl(url), `expected blocked: ${url}`).toMatchObject({
        allowed: false,
        code: "blocked_host",
        nothingSent: true,
      });
    }
    expect(guard.checkUrl("https://example.com/docs").allowed).toBe(true);
    expect(guard.checkUrl("http://172.32.0.1/").allowed).toBe(true);
    expect(guard.checkUrl("http://100.128.0.1/").allowed).toBe(true);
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

  it("enforces allowlist opt-in, blockedHosts precedence, and never-allowlistable metadata IPs", () => {
    const guard = new UrlGuard();
    // Metadata/link-local are silently dropped from allowlist and remain permanently blocked.
    guard.setAllowlistedPrivateHosts([
      "127.0.0.1:3000",
      "10.0.0.5",
      "169.254.169.254",
      "100.100.100.200",
      "metadata.google.internal",
      "[fe80::1]",
      "[fd00:ec2::254]",
    ]);

    expect(guard.checkUrl("http://127.0.0.1:3000/app").allowed).toBe(true);
    expect(guard.checkUrl("http://127.0.0.1:4000/app").allowed).toBe(false);
    expect(guard.checkUrl("http://10.0.0.5/").allowed).toBe(true);
    // IP literal rules never match by prefix/subdomain
    expect(guard.checkUrl("http://10.0.0.50/").allowed).toBe(false);
    expect(guard.checkUrl("http://169.254.169.254/").allowed).toBe(false);
    expect(guard.checkUrl("http://100.100.100.200/").allowed).toBe(false);
    expect(guard.checkUrl("http://metadata.google.internal/").allowed).toBe(false);
    expect(guard.checkUrl("http://[fe80::1]/").allowed).toBe(false);
    expect(guard.checkUrl("http://[fd00:ec2::254]/").allowed).toBe(false);

    // Explicit blockedHosts ALWAYS overrides allowlistedPrivateHosts
    guard.setBlockedHosts(["127.0.0.1:3000"]);
    expect(guard.checkUrl("http://127.0.0.1:3000/app")).toMatchObject({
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

    // Tracked tab hitting RFC1918 is cancelled
    expect(
      netGuard.handleWebRequestBefore({
        requestId: "r2",
        tabId: 7,
        url: "http://192.168.1.1/admin",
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
    const guard = new UrlGuard();
    const emittedEvents: Array<{ readonly method: string }> = [];
    const sentCommands: string[] = [];
    const detachedTabs: number[] = [];

    const yieldMgr = new HumanYieldManager({
      emitYield: () => {},
      emitResume: () => {},
      detachTabOnYield: async () => {},
      sendIsolatedEval: async () => ({}),
    });

    let netGuard!: NetworkNavigationGuard;
    const dbg = new DebuggerManager(
      {
        attach: async () => {},
        detach: async (target) => {
          if (target.tabId !== undefined) detachedTabs.push(target.tabId);
        },
        sendCommand: async (_target, method) => {
          sentCommands.push(method);
          return {};
        },
        getTargets: async () => [],
        getTab: async (tabId) => ({
          id: tabId,
          windowId: 1,
          url: "https://public-rebind.example/",
          active: true,
          pinned: false,
          incognito: false,
        }),
        getWindow: async () => ({ id: 1, focused: true, incognito: false, state: "normal" }),
        isAllowedFileSchemeAccess: async () => false,
        getExtensionId: () => "a".repeat(32),
      },
      guard,
      yieldMgr,
      {
        emitCdpEvent: (f) => emittedEvents.push({ method: f.method }),
        emitCdpDetach: () => {},
        emitHumanYield: () => {},
        emitTabRemoved: () => {},
        onCdpNetworkInspect: (tabId, method, params) => {
          return netGuard.handleCdpEvent(tabId, method, params) !== null;
        },
      },
    );

    let detachPromise: Promise<void> | null = null;
    netGuard = new NetworkNavigationGuard(guard, {
      isTrackedOrAttachedTab: (tabId) => dbg.isAttached(tabId),
      onViolation: (v) => {
        detachPromise = dbg.detachTab(v.tabId);
      },
    });

    await dbg.attachTab(10);
    expect(sentCommands).toContain("Network.enable");

    // Normal public Network.responseReceived is inspected locally and NOT forwarded (zero frame flood)
    dbg.handleDebuggerEvent({ tabId: 10 }, "Network.responseReceived", {
      response: { url: "https://public-rebind.example/", remoteIPAddress: "93.184.216.34" },
    });
    expect(emittedEvents.filter((e) => e.method.startsWith("Network."))).toHaveLength(0);

    // Attaching a child OOPIF arms zero-buffer Network.enable + Page.enable on the child session
    dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "child-oopif-1",
      targetInfo: { targetId: "t-child", type: "iframe", url: "https://cdn.example/frame" },
    });
    expect(sentCommands.filter((c) => c === "Network.enable").length).toBeGreaterThanOrEqual(2);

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
    expect(detachedTabs).toContain(10);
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
