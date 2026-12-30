// Security guards for desktop agent egress: SSRF/IMDS/RFC1918/DNS-rebinding, 302 bounce, cross-port loopback, ServiceWorker/SharedWorker, session.resolveHost.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  attachAgentEgressGuard,
  canonicalLoopbackOrigin,
  checkAgentEgressUrl,
  checkAgentEgressUrlWithDns,
} from "./egressGuard.ts";
import ranges from "../../../../../packages/secret-redaction/test/networkRangeCases.json" with { type: "json" };
import { runtimeTabIdFor } from "./AutomationPorts.ts";
import { createPreviewManager } from "../Manager.ts";
import { makeListenedWebContents, makeTestPort } from "../../test-fixtures/previewTestkit.ts";

const literal = (ip: string) => "http://" + (ip.includes(":") ? "[" + ip + "]" : ip) + "/";

describe("FA-P0-1 / W9 / B4: Desktop Electron agent egress guard", () => {
  it("blocks cloud IMDS, RFC1918, link-local, CGNAT, ULA, IPv4-mapped IPv6, DNS rebinding (incl. loopback), and DNS errors", async () => {
    for (const blocked of [
      ...ranges.blocked.map(literal),
      "http://metadata.google.internal/computeMetadata/v1/",
      "http://metadata.goog/",
    ]) {
      assert.equal(checkAgentEgressUrl(blocked).allowed, false, blocked);
    }
    for (const ip of ranges.loopback) assert.equal(checkAgentEgressUrl(literal(ip), { allowLoopback: false }).allowed, false, ip);
    for (const ip of ranges.public) assert.equal(checkAgentEgressUrl(literal(ip)).allowed, true, ip);
    assert.equal(checkAgentEgressUrl("http://127.0.0.1:5173/", { allowLoopback: false }).allowed, false);
    assert.equal(checkAgentEgressUrl("https://example.com/").allowed, true);

    for (const ip of ["169.254.169.254", "127.0.0.1", "::1", "::ffff:127.0.0.1"]) {
      const verdict = await checkAgentEgressUrlWithDns("https://evil-rebind.example.com/", {
        allowLoopback: true,
        lookup: async () => [{ address: ip, family: ip.includes(":") ? 6 : 4 }],
      });
      assert.equal(verdict.allowed, false, ip);
    }
    assert.equal((await checkAgentEgressUrlWithDns("https://fail.example/", { lookup: async () => { throw new Error("ENOTFOUND"); } })).allowed, false);
    assert.equal((await checkAgentEgressUrlWithDns("https://empty.example/", { lookup: async () => [] })).allowed, false);
    assert.equal((await checkAgentEgressUrlWithDns("http://localhost:3000/")).allowed, true);
  });

  it("blocks DNS-resolving 302 redirects, bounce-to-loopback redirects, file: subresources, and will-redirect on agent tabs", async () => {
    type BeforeReqFn = (details: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (res: Electron.CallbackResponse) => void) => void;
    type BeforeRedirFn = (details: Partial<Electron.OnBeforeRedirectListenerDetails>) => void;
    const hooks: { beforeRequest: BeforeReqFn | null; beforeRedirect: BeforeRedirFn | null } = { beforeRequest: null, beforeRedirect: null };
    const session = {
      webRequest: {
        onBeforeRequest: (fn: BeforeReqFn | null) => { hooks.beforeRequest = fn; },
        onBeforeRedirect: (fn: BeforeRedirFn | null) => { hooks.beforeRedirect = fn; },
        onCompleted: () => {},
        onErrorOccurred: () => {},
      },
    };
    let currentUrl = "https://public.attacker.example/start";
    let allowedLoopback: string | null = null;
    const redirectListeners: Array<(e: { preventDefault(): void }, url: string) => void> = [];
    const wc = {
      id: 701, session, isDestroyed: () => false, getURL: () => currentUrl,
      on: (ev: string, fn: (e: { preventDefault(): void }, url: string) => void) => { if (ev === "will-redirect") redirectListeners.push(fn); },
      once: () => {}, off: () => {},
    };
    const dispose = attachAgentEgressGuard(wc as never, {
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => allowedLoopback,
      lookup: async (host) => {
        if (host === "imds.attacker.example") return [{ address: "169.254.169.254", family: 4 }];
        if (host === "loopback.attacker.example") return [{ address: "127.0.0.1", family: 4 }];
        if (host === "nxdomain.attacker.example") throw new Error("ENOTFOUND");
        return [{ address: "93.184.216.34", family: 4 }];
      },
    });
    let prevented = false;
    for (const fn of redirectListeners) fn({ preventDefault: () => { prevented = true; } }, "http://169.254.169.254/");
    assert.equal(prevented, true);

    const runReq = (d: Partial<Electron.OnBeforeRequestListenerDetails>) => new Promise<Electron.CallbackResponse>((r) => hooks.beforeRequest!(d, r));
    for (const [id, target] of [[10, "http://imds.attacker.example/"], [11, "http://loopback.attacker.example/"], [12, "https://nxdomain.attacker.example/"]] as const) {
      hooks.beforeRedirect!({ id, url: currentUrl, redirectURL: target, webContentsId: 701 });
      assert.equal((await runReq({ id, url: target, resourceType: "mainFrame", webContentsId: 701 })).cancel, true, target);
    }
    currentUrl = "http://localhost:5173/";
    allowedLoopback = canonicalLoopbackOrigin(currentUrl);
    hooks.beforeRedirect!({ id: 20, url: "https://evil.example/bounce", redirectURL: "http://localhost:5173/admin", webContentsId: 701 });
    assert.equal((await runReq({ id: 20, url: "http://localhost:5173/admin", resourceType: "xhr", webContentsId: 701, initiatorOrigin: "http://localhost:5173" })).cancel, true);
    assert.equal((await runReq({ id: 23, url: "file:///etc/passwd", resourceType: "xhr", webContentsId: 701 })).cancel, true);
    dispose();
  });

  it("W9 P0-1: Manager scopes localhost authorization to exact origin and revokes it upon navigating to a public site", async () => {
    const kit = makeTestPort("darwin");
    let onBeforeRequest: ((d: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (res: Electron.CallbackResponse) => void) => void) | null = null;
    const session = { on: () => {}, off: () => {}, webRequest: { onBeforeRequest: (fn: typeof onBeforeRequest) => { onBeforeRequest = fn; }, onBeforeRedirect: () => {}, onCompleted: () => {}, onErrorOccurred: () => {} } };
    const guest = makeListenedWebContents(801);
    let guestUrl = "";
    Object.assign(guest.webContents, { session, getURL: () => guestUrl, loadURL: async (next: string) => { guestUrl = next; } });
    kit.setFromId((id) => (id === 801 ? guest.webContents : null));

    const manager = createPreviewManager(kit.port, {
      egress: { lookup: async (host) => { if (host === "broken-dns.example") throw new Error("EAI_AGAIN"); return [{ address: "93.184.216.34", family: 4 }]; } },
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
    assert.ok("kind" in (await port.openAgentTab({ requestId: `${port.epoch}.c:1`, url: "https://broken-dns.example/" })));
    const localRef = await port.openAgentTab({ requestId: `${port.epoch}.c:2`, url: "http://localhost:5173/" });
    assert.ok("tabId" in localRef);
    const runReq = (d: Partial<Electron.OnBeforeRequestListenerDetails>) => new Promise<Electron.CallbackResponse>((r) => onBeforeRequest!(d, r));
    assert.notEqual((await runReq({ id: 1, url: "http://localhost:5173/src/main.tsx", resourceType: "script", webContentsId: 801, initiatorOrigin: "http://localhost:5173" })).cancel, true);
    for (const [url, resourceType, initiatorOrigin] of [
      ["http://localhost:3873/lifecycle", "xhr", "http://localhost:5173"],
      ["ws://127.0.0.1:3873/ws", "webSocket", "http://localhost:5173"],
      ["http://localhost:5173/api", "xhr", "https://evil.example"],
      ["http://localhost:5173/api", "xhr", "null"],
    ] as const) {
      assert.equal((await runReq({ id: 3, url, resourceType, webContentsId: 801, initiatorOrigin })).cancel, true, url);
    }
    await port.navigate(`${port.epoch}.c:3`, localRef, "https://public.example.com/");
    guestUrl = "https://public.example.com/";
    guest.listeners.get("did-navigate")?.();
    assert.equal((await runReq({ id: 4, url: "http://localhost:5173/api", resourceType: "xhr", webContentsId: 801, initiatorOrigin: "https://public.example.com" })).cancel, true);
    port.dispose();
    await manager.destroy();
  });

  it("B4: closes ServiceWorker/SharedWorker egress bypass and uses Chromium session.resolveHost", async () => {
    let beforeReq: ((d: Partial<Electron.OnBeforeRequestListenerDetails>, cb: (res: Electron.CallbackResponse) => void) => void) | null = null;
    const session = {
      webRequest: { onBeforeRequest: (fn: typeof beforeReq) => { beforeReq = fn; }, onBeforeRedirect: () => {}, onCompleted: () => {}, onErrorOccurred: () => {} },
      resolveHost: async (host: string) => ({ endpoints: [{ address: host === "rebind.test" ? "169.254.169.254" : "93.184.216.34" }] }),
    };
    const dispose = attachAgentEgressGuard({ id: 901, session, isDestroyed: () => false, getURL: () => "http://localhost:5173/", on: () => {}, once: () => {}, off: () => {} } as never, {
      isAgent: () => true,
      getAllowedLoopbackOrigin: () => "http://localhost:5173",
    });
    const runReq = (d: Partial<Electron.OnBeforeRequestListenerDetails>) => new Promise<Electron.CallbackResponse>((r) => beforeReq!(d, r));
    for (const [id, url, initiatorOrigin, webContentsId] of [
      [1, "http://169.254.169.254/latest/meta-data/", "https://evil.example", undefined],
      [2, "http://127.0.0.1:3873/lifecycle", "http://localhost:5173", undefined],
      [3, "http://localhost:5173/api", undefined, undefined],
      [4, "https://rebind.test/meta", "https://evil.example", -1],
      [5, "file:///etc/passwd", "https://evil.example", undefined],
    ] as const) {
      assert.equal((await runReq({ id, url, resourceType: "xhr", ...(initiatorOrigin ? { initiatorOrigin } : {}), ...(webContentsId !== undefined ? { webContentsId } : {}) })).cancel, true, url);
    }
    assert.notEqual((await runReq({ id: 6, url: "http://localhost:5173/api", resourceType: "xhr", initiatorOrigin: "http://localhost:5173" })).cancel, true);
    dispose();
    // Lingering SW in an agent session stays blocked after tab closes.
    assert.equal((await runReq({ id: 7, url: "http://169.254.169.254/", resourceType: "xhr", initiatorOrigin: "https://evil.example" })).cancel, true);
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
