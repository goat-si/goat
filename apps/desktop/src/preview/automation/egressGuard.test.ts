import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  attachAgentRedirectEgressGuard,
  checkAgentEgressUrl,
  checkAgentEgressUrlWithDns,
  classifyIpAddress,
} from "./egressGuard.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { createTabStore } from "../TabLife.ts";
import { makeTestPort } from "../../test-fixtures/previewTestkit.ts";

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
        cdp: async () => "unavailable",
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
    attachAgentRedirectEgressGuard(fakeWc, () => agentOwned, (url) => blocked.push(url));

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
});
