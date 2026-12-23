import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  attachAgentEgressGuard,
  canonicalLoopbackOrigin,
  checkAgentEgressUrl,
  checkAgentEgressUrlWithDns,
  classifyIpAddress,
} from "./egressGuard.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { createPreviewManager } from "../Manager.ts";
import { createTabStore } from "../TabLife.ts";
import { makeListenedWebContents, makeTestPort } from "../../test-fixtures/previewTestkit.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";

describe("FA-P0-1: Desktop Electron agent egress guard", () => {
  it("blocks cloud IMDS, RFC1918, link-local, CGNAT, ULA, and IPv4-mapped IPv6 addresses while allowing public & localhost", () => {
    for (const blocked of [
      "http://169.254.169.254/latest/meta-data/",
      "http://169.254.170.2/v2/credentials",
      "http://100.100.100.200/latest/meta-data/",
      "http://192.0.0.192/opc/v2/instance/",
      "http://10.0.0.1/admin",
      "http://172.16.0.5/",
      "http://192.168.1.1/",
      "http://0.0.0.0:8080/",
      "http://[fd00:ec2::254]/latest/meta-data/",
      "http://[fe80::1]/",
      "http://[::ffff:169.254.169.254]/",
      "http://[::ffff:10.0.0.1]/",
      "http://metadata.google.internal/computeMetadata/v1/",
      "http://metadata.goog/",
      "http://instance-data.ec2.internal/",
    ]) {
      const verdict = checkAgentEgressUrl(blocked);
      assert.equal(verdict.allowed, false, `Expected ${blocked} to be blocked`);
    }

    assert.equal(checkAgentEgressUrl("https://example.com/").allowed, true);
    assert.equal(checkAgentEgressUrl("http://localhost:3000/").allowed, true);
    assert.equal(checkAgentEgressUrl("http://127.0.0.1:5173/").allowed, true);
    assert.equal(checkAgentEgressUrl("http://[::1]:5173/").allowed, true);
    assert.equal(checkAgentEgressUrl("http://127.0.0.1:5173/", { allowLoopback: false }).allowed, false);
    assert.equal(classifyIpAddress("8.8.8.8"), "public");
    assert.equal(classifyIpAddress("127.0.0.1"), "loopback");
    assert.equal(classifyIpAddress("169.254.169.254"), "blocked");
  });

  it("blocks hostnames whose DNS records resolve to private/IMDS or loopback IPs (DNS rebinding guard) even when allowLoopback is true", async () => {
    const blocked = await checkAgentEgressUrlWithDns("https://rebind.example.com/", {
      lookup: async () => [
        { address: "93.184.216.34", family: 4 },
        { address: "169.254.169.254", family: 4 },
      ],
    });
    assert.equal(blocked.allowed, false);

    // P1-1: External hostnames resolving to loopback (127.0.0.1 / ::1 / ::ffff:127.0.0.1) MUST be refused
    // even with default allowLoopback: true, while explicit localhost/127.0.0.1 remains allowed.
    for (const loopbackIp of ["127.0.0.1", "::1", "::ffff:127.0.0.1"]) {
      const rebindLoopback = await checkAgentEgressUrlWithDns("https://evil-rebind.example.com/", {
        allowLoopback: true,
        lookup: async () => [{ address: loopbackIp, family: loopbackIp.includes(":") ? 6 : 4 }],
      });
      assert.equal(rebindLoopback.allowed, false, `Expected external host -> ${loopbackIp} to be blocked`);
    }
    assert.equal((await checkAgentEgressUrlWithDns("http://127.0.0.1:3000/")).allowed, true);
    assert.equal((await checkAgentEgressUrlWithDns("http://localhost:3000/")).allowed, true);

    const allowed = await checkAgentEgressUrlWithDns("https://public.example.com/", {
      lookup: async () => [{ address: "93.184.216.34", family: 4 }],
    });
    assert.equal(allowed.allowed, true);
  });

  it("prevents agent AutomationPorts.openAgentTab and navigate from opening IMDS/RFC1918 targets while permitting localhost", async () => {
    const store = createTabStore(makeTestPort("darwin").port);
    const openedUrls: string[] = [];
    const navigatedUrls: string[] = [];
    const ports = createAutomationPorts({
      epoch: EPOCH,
      newTabId: () => "tab-1",
      egress: {
        lookup: async (host) =>
          host === "internal-rebind.example"
            ? [{ address: "10.0.0.42", family: 4 }]
            : host === "loopback-rebind.example"
              ? [{ address: "127.0.0.1", family: 4 }]
              : [{ address: "93.184.216.34", family: 4 }],
      },
      renderer: {
        open({ threadKey, tabId, url }) {
          openedUrls.push(url);
          const runtimeId = runtimeTabIdFor(threadKey, tabId) ?? "";
          const state = {
            tabId: runtimeId,
            webContentsId: 101,
            navStatus: { kind: "Success" as const, url, title: "Local" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system" as const,
            audioMuted: false,
            audible: false,
            controller: "agent" as const,
            capturing: false,
            unresponsive: false,
            downloading: false,
            slowLoading: false,
            updatedAt: "2026-12-06T00:00:00.000Z",
          };
          store.set(runtimeId, state);
          store.emitIfCurrent(runtimeId, state);
          return true;
        },
        close: () => true,
      },
      tabs: {
        state: (id) => store.get().get(id) ?? null,
        subscribe: (listener) => store.subscribe(listener),
        navigate: async (_id, url) => {
          navigatedUrls.push(url);
        },
        goBack: async () => undefined,
        goForward: async () => undefined,
        observeSources: async () => "unavailable",
        cdp: async () => readyCdpStub(),
      },
    });

    const port = ports.portFor("local:t1");
    const imdsOpen = await port.openAgentTab({ requestId: `${EPOCH}.c:1`, url: "http://169.254.169.254/latest/meta-data/" });
    assert.ok("kind" in imdsOpen && imdsOpen.kind === "refused" && imdsOpen.reason === "params_not_allowed");

    const dnsRebindOpen = await port.openAgentTab({ requestId: `${EPOCH}.c:2`, url: "https://internal-rebind.example/secret" });
    assert.ok("kind" in dnsRebindOpen && dnsRebindOpen.kind === "refused" && dnsRebindOpen.reason === "params_not_allowed");
    const loopbackRebindOpen = await port.openAgentTab({ requestId: `${EPOCH}.c:2b`, url: "https://loopback-rebind.example/lifecycle" });
    assert.ok("kind" in loopbackRebindOpen && loopbackRebindOpen.kind === "refused" && loopbackRebindOpen.reason === "params_not_allowed");
    assert.equal(openedUrls.length, 0);

    const localTab = await port.openAgentTab({ requestId: `${EPOCH}.c:3`, url: "http://localhost:3000/" });
    assert.ok(!("kind" in localTab));

    const privNav = await port.navigate(`${EPOCH}.c:4`, localTab, "http://192.168.1.10/admin");
    assert.equal(privNav.kind, "refused");
    assert.equal(navigatedUrls.length, 0);

    ports.destroy();
  });

  it("blocks will-redirect to IMDS/private IP on agent tabs while leaving person tabs unaffected", () => {
    const handlers = new Map<string, Array<(event: { preventDefault(): void }, url: string) => void>>();
    const fakeWc = {
      on(event: string, fn: (e: { preventDefault(): void }, url: string) => void) {
        const list = handlers.get(event) ?? [];
        list.push(fn);
        handlers.set(event, list);
      },
    } as unknown as Electron.WebContents;

    let agentOwned = true;
    const blocked: string[] = [];
    // The guard TabLife installs on every guest (createWebContentsEgressRegistry -> attachAgentEgressGuard).
    attachAgentEgressGuard(fakeWc, { isAgent: () => agentOwned, onBlocked: (url) => blocked.push(url) });

    let prevented = false;
    for (const fn of handlers.get("will-redirect") ?? []) {
      fn({ preventDefault: () => { prevented = true; } }, "http://169.254.169.254/latest/meta-data/");
    }
    assert.equal(prevented, true);
    assert.deepEqual(blocked, ["http://169.254.169.254/latest/meta-data/"]);

    // Person-owned tab is not blocked by the agent redirect guard.
    agentOwned = false;
    prevented = false;
    for (const fn of handlers.get("will-redirect") ?? []) {
      fn({ preventDefault: () => { prevented = true; } }, "http://192.168.1.1/");
    }
    assert.equal(prevented, false);
  });

  it("W9 P0-1: checkAgentEgressUrlWithDns fails closed on DNS lookup error and empty results by default", async () => {
    const dnsError = await checkAgentEgressUrlWithDns("https://unresolvable.attacker.example/", {
      lookup: async () => {
        throw new Error("ENOTFOUND");
      },
    });
    assert.equal(dnsError.allowed, false, "DNS lookup errors must fail closed by default");

    const emptyDns = await checkAgentEgressUrlWithDns("https://empty.attacker.example/", {
      lookup: async () => [],
    });
    assert.equal(emptyDns.allowed, false, "empty DNS results must fail closed by default");
  });

  it("W9 P0-1: session webRequest blocks DNS-resolving 302 redirects, bounce-to-loopback redirects, subresources/WS, and DNS failures", async () => {
    type BeforeReqFn = (
      details: Partial<Electron.OnBeforeRequestListenerDetails>,
      cb: (response: Electron.CallbackResponse) => void,
    ) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = {
      beforeRequest: null,
      beforeRedirect: null,
    };
    const completedIds: number[] = [];

    const session = {
      webRequest: {
        onBeforeRequest: (fn: BeforeReqFn | null) => { hooks.beforeRequest = fn; },
        onBeforeRedirect: (fn: BeforeRedirFn | null) => { hooks.beforeRedirect = fn; },
        onCompleted: (fn: ((details: { id: number }) => void) | null) => {
          if (fn) completedIds.push(1);
        },
        onErrorOccurred: () => {},
      },
    };

    let currentUrl = "https://public.attacker.example/start";
    let allowedLoopback: string | null = null;
    const blocked: Array<{ url: string; reason: string }> = [];
    const wc = {
      id: 701,
      session,
      isDestroyed: () => false,
      getURL: () => currentUrl,
      on: () => {},
      once: () => {},
      off: () => {},
    };

    const dispose = attachAgentEgressGuard(wc as never, {
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => allowedLoopback,
      lookup: async (host) => {
        if (host === "imds.attacker.example") return [{ address: "169.254.169.254", family: 4 }];
        if (host === "lan.attacker.example") return [{ address: "10.0.0.1", family: 4 }];
        if (host === "loopback.attacker.example") return [{ address: "127.0.0.1", family: 4 }];
        if (host === "nxdomain.attacker.example") throw new Error("ENOTFOUND");
        return [{ address: "93.184.216.34", family: 4 }];
      },
      onBlocked: (url, reason) => blocked.push({ url, reason }),
    });

    const onBeforeRequest = hooks.beforeRequest;
    const onBeforeRedirect = hooks.beforeRedirect;
    assert.ok(onBeforeRequest);
    assert.ok(onBeforeRedirect);
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => onBeforeRequest(details, resolve));

    // 302 redirect to DNS-resolving IMDS, RFC1918, and 127.0.0.1 from public origin must be cancelled.
    for (const [reqId, target] of [
      [10, "http://imds.attacker.example/latest/meta-data/"],
      [11, "http://lan.attacker.example/admin"],
      [12, "http://loopback.attacker.example/lifecycle/cua/events"],
      [13, "https://nxdomain.attacker.example/fail-closed"],
    ] as const) {
      onBeforeRedirect({ id: reqId, url: currentUrl, redirectURL: target, webContentsId: 701 });
      const res = await runReq({ id: reqId, url: target, resourceType: "mainFrame", webContentsId: 701 });
      assert.equal(res.cancel, true, `302 redirect to ${target} must be cancelled`);
    }

    // Bounce attack: authorized localhost:5173 -> https://evil.example/bounce -> 302 -> http://localhost:5173/admin
    currentUrl = "http://localhost:5173/";
    allowedLoopback = canonicalLoopbackOrigin(currentUrl);
    onBeforeRedirect({ id: 20, url: "https://evil.example/bounce", redirectURL: "http://localhost:5173/admin", webContentsId: 701 });
    const bounceRes = await runReq({
      id: 20,
      url: "http://localhost:5173/admin",
      resourceType: "xhr",
      webContentsId: 701,
      initiatorOrigin: "http://localhost:5173",
    });
    assert.equal(bounceRes.cancel, true, "public bounce redirect back into localhost must be cancelled");

    // Same-origin localhost redirect (http://localhost:5173/login -> http://localhost:5173/home) is allowed.
    onBeforeRedirect({ id: 21, url: "http://localhost:5173/login", redirectURL: "http://localhost:5173/home", webContentsId: 701 });
    const sameOriginRedir = await runReq({
      id: 21,
      url: "http://localhost:5173/home",
      resourceType: "mainFrame",
      webContentsId: 701,
    });
    assert.notEqual(sameOriginRedir.cancel, true, "same-origin localhost dev redirect must remain allowed");

    // Safe non-network subresource schemes (data:, blob:) remain allowed, while file: is blocked.
    const dataImg = await runReq({ id: 22, url: "data:image/png;base64,AAAA", resourceType: "image", webContentsId: 701 });
    assert.notEqual(dataImg.cancel, true);
    const fileFetch = await runReq({ id: 23, url: "file:///etc/passwd", resourceType: "xhr", webContentsId: 701 });
    assert.equal(fileFetch.cancel, true);

    assert.ok(blocked.length >= 5);
    dispose();
  });

  it("W9 P0-1: Manager openAgentTab('http://localhost:5173') preserves same-origin dev previews, blocks cross-port/cross-origin loopback, and fails closed on DNS errors", async () => {
    const kit = makeTestPort("darwin");
    let onBeforeRequest:
      | ((details: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (res: Electron.CallbackResponse) => void) => void)
      | null = null;
    const session = {
      on: () => {},
      off: () => {},
      webRequest: {
        onBeforeRequest: (fn: typeof onBeforeRequest) => { onBeforeRequest = fn; },
        onBeforeRedirect: () => {},
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
    };
    const guest = makeListenedWebContents(801);
    let guestUrl = "";
    Object.assign(guest.webContents, {
      session,
      getURL: () => guestUrl,
      loadURL: async (next: string) => {
        guestUrl = next;
      },
    });
    kit.setFromId((id) => (id === 801 ? guest.webContents : null));

    const manager = createPreviewManager(kit.port, {
      egress: {
        lookup: async (host) => {
          if (host === "broken-dns.example") throw new Error("EAI_AGAIN");
          return [{ address: "93.184.216.34", family: 4 }];
        },
      },
    });

    manager.subscribeAgentTabRequests((req) => {
      if (req.action !== "open") return;
      const runtimeTabId = runtimeTabIdFor(req.threadKey, req.tabId);
      if (!runtimeTabId) return;
      void (async () => {
        await manager.createTab(runtimeTabId);
        await manager.prepareWebview(guest.webContents as never);
        await manager.registerWebview(runtimeTabId, 801);
        guestUrl = req.url;
        guest.listeners.get("did-navigate")?.();
      })();
    });

    const port = manager.automation.portFor("local:thread-egress");

    // 1. Manager defaults failClosedOnDnsError: true, refusing unresolvable hosts.
    const dnsFailOpen = await port.openAgentTab({ requestId: `${port.epoch}.c:1`, url: "https://broken-dns.example/" });
    assert.ok("kind" in dnsFailOpen && dnsFailOpen.kind === "refused" && dnsFailOpen.reason === "params_not_allowed");

    // 2. Explicit openAgentTab("http://localhost:5173") succeeds and permits same-origin HTTP + WS subrequests.
    const localRef = await port.openAgentTab({ requestId: `${port.epoch}.c:2`, url: "http://localhost:5173/" });
    assert.ok("tabId" in localRef, "explicit openAgentTab('http://localhost:5173') must succeed");
    assert.ok(onBeforeRequest);

    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => onBeforeRequest!(details, resolve));

    const sameOriginScript = await runReq({
      id: 1,
      url: "http://localhost:5173/src/main.tsx",
      resourceType: "script",
      webContentsId: 801,
      initiatorOrigin: "http://localhost:5173",
    });
    assert.notEqual(sameOriginScript.cancel, true, "same-origin localhost subresource must pass");

    const sameOriginWs = await runReq({
      id: 2,
      url: "ws://localhost:5173/__vite_hmr",
      resourceType: "webSocket",
      webContentsId: 801,
      initiatorOrigin: "http://localhost:5173",
    });
    assert.notEqual(sameOriginWs.cancel, true, "same-origin localhost HMR WebSocket must pass");

    // 3. Cross-port loopback (e.g. goat2-host :3873) and cross-origin/opaque iframe access to localhost:5173 are blocked.
    for (const [url, resourceType, initiatorOrigin] of [
      ["http://localhost:3873/lifecycle/cua/events", "xhr", "http://localhost:5173"],
      ["http://127.0.0.1:3873/lifecycle/cua/events", "xhr", "http://localhost:5173"],
      ["ws://127.0.0.1:3873/ws", "webSocket", "http://localhost:5173"],
      ["http://localhost:5173/api/secret", "xhr", "https://evil.example"],
      ["http://localhost:5173/api/secret", "xhr", "null"],
    ] as const) {
      const res = await runReq({ id: 3, url, resourceType, webContentsId: 801, initiatorOrigin });
      assert.equal(res.cancel, true, `Expected ${resourceType} ${url} from ${initiatorOrigin} to be blocked`);
    }

    // 4. Navigating the agent tab to a public site revokes localhost:5173 loopback authorization.
    const navReceipt = await port.navigate(`${port.epoch}.c:3`, localRef, "https://public.example.com/");
    assert.equal(navReceipt.kind, "dispatched");
    guestUrl = "https://public.example.com/";
    guest.listeners.get("did-navigate")?.();

    const postNavLocalFetch = await runReq({
      id: 4,
      url: "http://localhost:5173/api",
      resourceType: "xhr",
      webContentsId: 801,
      initiatorOrigin: "https://public.example.com",
    });
    assert.equal(postNavLocalFetch.cancel, true, "public page must not access previously visited localhost:5173");

    port.dispose();
    await manager.destroy();
  });

  it("B4: closes ServiceWorker / SharedWorker egress bypass when webContentsId is undefined or negative", async () => {
    type BeforeReqFn = (
      details: Partial<Electron.OnBeforeRequestListenerDetails>,
      cb: (response: Electron.CallbackResponse) => void,
    ) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = {
      beforeRequest: null,
      beforeRedirect: null,
    };
    const session = {
      webRequest: {
        onBeforeRequest: (fn: BeforeReqFn | null) => { hooks.beforeRequest = fn; },
        onBeforeRedirect: (fn: BeforeRedirFn | null) => { hooks.beforeRedirect = fn; },
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
    };
    const blocked: Array<{ url: string; reason: string }> = [];
    const wc = {
      id: 901,
      session,
      isDestroyed: () => false,
      getURL: () => "http://localhost:5173/",
      on: () => {},
      once: () => {},
      off: () => {},
    };
    const dispose = attachAgentEgressGuard(wc as never, {
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => "http://localhost:5173",
      lookup: async (host) => {
        if (host === "imds.attacker.example") return [{ address: "169.254.169.254", family: 4 }];
        if (host === "rebind.attacker.example") return [{ address: "127.0.0.1", family: 4 }];
        return [{ address: "93.184.216.34", family: 4 }];
      },
      onBlocked: (url, reason) => blocked.push({ url, reason }),
    });
    assert.ok(hooks.beforeRequest);
    assert.ok(hooks.beforeRedirect);
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => hooks.beforeRequest!(details, resolve));

    // ServiceWorker requests arrive with webContentsId === undefined (or -1).
    for (const [id, url, initiatorOrigin, wcId] of [
      [101, "http://169.254.169.254/latest/meta-data/", "https://evil.example", undefined],
      [102, "http://10.0.0.1/internal", "https://evil.example", undefined],
      [103, "http://127.0.0.1:3873/lifecycle/cua/events", "http://localhost:5173", undefined],
      [104, "http://localhost:5173/api/secret", "https://evil.example", undefined],
      [105, "http://localhost:5173/api/secret", undefined, undefined],
      [106, "http://imds.attacker.example/", "https://evil.example", -1],
      [107, "http://rebind.attacker.example/", "https://evil.example", undefined],
      [108, "file:///etc/passwd", "https://evil.example", undefined],
    ] as const) {
      const res = await runReq({
        id,
        url,
        resourceType: "xhr",
        ...(initiatorOrigin !== undefined ? { initiatorOrigin } : {}),
        ...(wcId !== undefined ? { webContentsId: wcId } : {}),
      });
      assert.equal(res.cancel, true, `ServiceWorker request ${url} (initiator=${initiatorOrigin ?? "none"}) must be cancelled`);
    }

    // ServiceWorker redirect bounce back into authorized localhost must also be cancelled.
    hooks.beforeRedirect({ id: 109, url: "https://evil.example/bounce", redirectURL: "http://localhost:5173/admin" });
    const bounceRes = await runReq({
      id: 109,
      url: "http://localhost:5173/admin",
      resourceType: "xhr",
      initiatorOrigin: "http://localhost:5173",
    });
    assert.equal(bounceRes.cancel, true, "ServiceWorker bounce redirect to localhost must be cancelled");

    // Same-origin authorized localhost SW fetch and public HTTPS SW fetch remain allowed.
    const sameOriginSw = await runReq({
      id: 110,
      url: "http://localhost:5173/api/data",
      resourceType: "xhr",
      initiatorOrigin: "http://localhost:5173",
    });
    assert.notEqual(sameOriginSw.cancel, true, "same-origin authorized localhost SW fetch must be allowed");

    const publicSw = await runReq({
      id: 111,
      url: "https://cdn.example.com/app.js",
      resourceType: "script",
      initiatorOrigin: "https://app.example.com",
    });
    assert.notEqual(publicSw.cancel, true, "public HTTPS SW fetch must be allowed");

    // Even after the agent tab closes, a lingering SW in that session stays guarded against SSRF.
    dispose();
    const postDisposeImds = await runReq({
      id: 112,
      url: "http://169.254.169.254/latest/meta-data/",
      resourceType: "xhr",
      initiatorOrigin: "https://evil.example",
    });
    assert.equal(postDisposeImds.cancel, true, "lingering SW in an agent session must still be blocked");
    assert.ok(blocked.length >= 9);
  });

  it("B4 R1-P1-9: uses Chromium session.resolveHost when available so worker DNS matches the session resolver", async () => {
    const resolvedHosts: string[] = [];
    let onBeforeRequestListener:
      | ((
          details: Electron.OnBeforeRequestListenerDetails,
          callback: (response: Electron.CallbackResponse) => void,
        ) => void)
      | null = null;

    const session = {
      webRequest: {
        onBeforeRequest: (listener: typeof onBeforeRequestListener) => {
          onBeforeRequestListener = listener;
        },
        onBeforeRedirect: () => {},
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
      resolveHost: async (host: string) => {
        resolvedHosts.push(host);
        if (host === "rebind-chromium.test") {
          return { endpoints: [{ address: "169.254.169.254" }] };
        }
        return { endpoints: [{ address: "93.184.216.34" }] };
      },
    };
    const agentWc = {
      id: 401,
      session,
      getURL: () => "https://example.com/app",
      on: () => {},
      off: () => {},
    };
    const blocked: Array<{ url: string; reason: string }> = [];
    const dispose = attachAgentEgressGuard(agentWc, {
      isAgent: () => true,
      onBlocked: (url, reason) => blocked.push({ url, reason }),
    });
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => {
        onBeforeRequestListener!(
          {
            id: 1,
            url: "https://example.com/",
            method: "GET",
            resourceType: "xhr",
            referrer: "",
            timestamp: Date.now(),
            ...details,
          } as Electron.OnBeforeRequestListenerDetails,
          resolve,
        );
      });

    const rebindRes = await runReq({
      id: 10,
      url: "https://rebind-chromium.test/latest/meta-data/",
      referrer: "https://example.com/",
    });
    assert.equal(rebindRes.cancel, true, "Chromium session.resolveHost private IP must block worker request");

    const publicRes = await runReq({
      id: 11,
      url: "https://public-chromium.test/api",
      referrer: "https://example.com/",
    });
    assert.equal(publicRes.cancel, undefined, "Chromium session.resolveHost public IP must be allowed");
    assert.deepEqual(resolvedHosts, ["rebind-chromium.test", "public-chromium.test"]);
    assert.equal(blocked.length, 1);
    dispose();
  });
  it("Wave 19: a person's LAN tab keeps its own-origin worker egress once no agent tab is active, never while one is", async () => {
    type BeforeReqFn = (
      details: Partial<Electron.OnBeforeRequestListenerDetails>,
      cb: (response: Electron.CallbackResponse) => void,
    ) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = {
      beforeRequest: null,
      beforeRedirect: null,
    };
    const session = {
      webRequest: {
        onBeforeRequest: (fn: BeforeReqFn | null) => { hooks.beforeRequest = fn; },
        onBeforeRedirect: (fn: BeforeRedirFn | null) => { hooks.beforeRedirect = fn; },
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
    };
    const tab = (id: number, url: string) => ({
      id,
      session,
      isDestroyed: () => false,
      getURL: () => url,
      on: () => {},
      once: () => {},
      off: () => {},
    });
    let agentActive = true;
    let dnsGate: Promise<void> | undefined;
    const lookup = async (host: string) => {
      if (dnsGate) await dnsGate;
      if (host === "nas.local") return [{ address: "192.168.1.60", family: 4 }];
      if (host === "rebind.local") return [{ address: "169.254.169.254", family: 4 }];
      if (host === "loop.local") return [{ address: "127.0.0.1", family: 4 }];
      return [{ address: "93.184.216.34", family: 4 }];
    };
    const blocked: string[] = [];
    const common = { lookup, onBlocked: (url: string) => blocked.push(url) };
    const disposers = [
      // The agent works in the LAN tab, then hands it back to the person.
      attachAgentEgressGuard(tab(951, "http://192.168.1.50:8080/app") as never, { ...common, isAgent: () => agentActive }),
      attachAgentEgressGuard(tab(952, "http://nas.local:5000/") as never, { ...common, isAgent: () => false }),
      attachAgentEgressGuard(tab(953, "http://[fd12:3456::7]:8443/") as never, { ...common, isAgent: () => false }),
      attachAgentEgressGuard(tab(954, "http://169.254.169.254/") as never, { ...common, isAgent: () => false }),
      attachAgentEgressGuard(tab(955, "http://rebind.local/") as never, { ...common, isAgent: () => false }),
      attachAgentEgressGuard(tab(956, "http://loop.local/") as never, { ...common, isAgent: () => false }),
    ];
    const runReq = (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      new Promise<Electron.CallbackResponse>((resolve) => hooks.beforeRequest!(details, resolve));
    let nextId = 3000;
    const worker = (
      url: string,
      initiatorOrigin: string | undefined,
      extra: Partial<Electron.OnBeforeRequestListenerDetails> = {},
    ) =>
      runReq({
        id: nextId++,
        url,
        resourceType: "xhr",
        ...(initiatorOrigin !== undefined ? { initiatorOrigin } : {}),
        ...extra,
      });

    // While an agent tab is active, every worker request to a private address stays cancelled.
    for (const [url, initiator] of [
      ["http://192.168.1.50:8080/api", "http://192.168.1.50:8080"],
      ["http://nas.local:5000/api", "http://nas.local:5000"],
      ["http://[fd12:3456::7]:8443/api", "http://[fd12:3456::7]:8443"],
    ] as const) {
      assert.equal((await worker(url, initiator)).cancel, true, "active agent: " + url);
      assert.equal((await worker(url, initiator, { webContentsId: -1 })).cancel, true, "active agent (wcId -1): " + url);
    }

    agentActive = false;
    // No agent tab is active: a person's open LAN page reaches its own origin from its workers.
    for (const [url, initiator] of [
      ["http://192.168.1.50:8080/api", "http://192.168.1.50:8080"],
      ["ws://192.168.1.50:8080/live", "http://192.168.1.50:8080"],
      ["http://nas.local:5000/api", "http://nas.local:5000"],
      ["http://[fd12:3456::7]:8443/api", "http://[fd12:3456::7]:8443"],
    ] as const) {
      assert.notEqual((await worker(url, initiator)).cancel, true, "person LAN same-origin: " + url);
    }
    assert.notEqual(
      (await worker("http://192.168.1.50:8080/api", undefined, { referrer: "http://192.168.1.50:8080/app" })).cancel,
      true,
      "person LAN same-origin via referrer",
    );

    // Everything else stays fail-closed.
    for (const [url, initiator, why] of [
      ["http://192.168.1.1/admin", "http://192.168.1.50:8080", "cross-origin LAN target"],
      ["http://192.168.1.50:9090/api", "http://192.168.1.50:8080", "same host, other port"],
      ["https://192.168.1.50:8080/api", "http://192.168.1.50:8080", "same host, other scheme"],
      ["http://192.168.1.77/api", "http://192.168.1.77", "LAN origin no person tab has open"],
      ["http://169.254.169.254/latest/meta-data/", "http://169.254.169.254", "link-local IMDS person tab"],
      ["http://rebind.local/", "http://rebind.local", "LAN hostname resolving to IMDS"],
      ["http://loop.local/", "http://loop.local", "LAN hostname resolving to loopback"],
      ["http://10.0.0.1/internal", "https://evil.example", "public initiator"],
      ["http://192.168.1.50:8080/api", undefined, "no initiator"],
      ["http://192.168.1.50:8080/api", "null", "opaque initiator"],
    ] as const) {
      assert.equal((await worker(url, initiator)).cancel, true, why);
    }

    // A redirect bounce into the person's LAN origin from elsewhere stays cancelled.
    hooks.beforeRedirect!({ id: 3999, url: "https://evil.example/bounce", redirectURL: "http://192.168.1.50:8080/admin" });
    assert.equal(
      (await runReq({ id: 3999, url: "http://192.168.1.50:8080/admin", resourceType: "xhr", initiatorOrigin: "http://192.168.1.50:8080" })).cancel,
      true,
      "redirect bounce into the LAN origin",
    );

    // An agent that becomes active while the DNS check is pending ends the exception before admission.
    let releaseDns: (() => void) | undefined;
    dnsGate = new Promise<void>((resolve) => { releaseDns = resolve; });
    const racing = worker("http://nas.local:5000/api", "http://nas.local:5000");
    await new Promise((resolve) => setImmediate(resolve));
    agentActive = true;
    releaseDns!();
    assert.equal((await racing).cancel, true, "agent became active during the DNS check");
    dnsGate = undefined;

    // The agent stays: the exception is gone.
    assert.equal((await worker("http://192.168.1.50:8080/api", "http://192.168.1.50:8080")).cancel, true, "agent active again");
    assert.ok(blocked.length > 0);
    for (const dispose of disposers) dispose();
  });

  it("lets a person's workers go once the last agent tab has closed, and keeps holding an agent site's leftover worker", async (t) => {
    t.mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
    let beforeRequest: ((details: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (response: Electron.CallbackResponse) => void) => void) | null = null;
    const session = { webRequest: { onBeforeRequest: (fn: typeof beforeRequest) => { beforeRequest = fn; }, onBeforeRedirect: () => {}, onCompleted: () => {}, onErrorOccurred: () => {} } };
    const attach = (id: number, url: () => string, isAgent: () => boolean) =>
      attachAgentEgressGuard({ id, session, isDestroyed: () => false, getURL: url, on: () => {}, once: () => {}, off: () => {} } as never, {
        isAgent, lookup: async () => [{ address: "93.184.216.34", family: 4 }],
      });
    let nextId = 7_000;
    const blocks = async (details: Partial<Electron.OnBeforeRequestListenerDetails>) =>
      (await new Promise<Electron.CallbackResponse>((resolve) => beforeRequest!({ id: nextId++, resourceType: "xhr", ...details }, resolve))).cancel === true;
    const devWorker = { url: "http://localhost:8080/api", initiatorOrigin: "http://localhost:3000" };
    const agentSiteWorker = { url: "http://10.0.0.1/internal", initiatorOrigin: "https://frame.agent.example" };

    let personUrl = "http://localhost:3000/";
    const person = attach(801, () => personUrl, () => false);
    assert.equal(await blocks(devWorker), false, "no agent was ever here");

    let handedBack = false;
    const first = attach(802, () => "https://agent.example/", () => !handedBack);
    const second = attach(803, () => "https://agent.example/other", () => true);
    await blocks({ webContentsId: 802, resourceType: "subFrame", url: "https://frame.agent.example/widget" });
    assert.equal(await blocks(devWorker), true, "an agent tab is open");
    handedBack = true;
    second();
    t.mock.timers.tick(60_000);
    assert.equal(await blocks(devWorker), true, "a worker the agent started may still run");
    first();
    t.mock.timers.tick(5 * 60_000);
    assert.equal(await blocks(devWorker), false, "the person's dev server worker reaches its other port again");
    assert.equal(await blocks({ url: "http://10.0.0.1/internal", initiatorOrigin: "https://person.example" }), false);
    assert.equal(await blocks(agentSiteWorker), true, "a sync event can still wake the worker of a site the agent showed");
    assert.equal(await blocks({ url: "http://10.0.0.1/internal" }), true, "that worker may send its request without naming its site");
    personUrl = "https://frame.agent.example/";
    assert.equal(await blocks(agentSiteWorker), false, "the person opened that site themselves");

    const again = attach(804, () => "about:blank", () => true);
    assert.equal(await blocks(devWorker), true, "a new agent tab brings the rules back at once");
    again();
    person();
  });
});
