// Track 6A-2 security tests: the person's agent browser policy closes every headless egress path (red first: without
// the policy hooks in egressPolicy.ts and main.ts these fail).
import * as NodeNet from "node:net";
import { afterEach, describe, expect, it } from "vitest";
import { installAgentBrowserPolicy } from "../src/browserPolicy.ts";
import {
  isAllowedEgressHost,
  isAllowedNavigationUrl,
  isAllowedSubrequest,
  resolveAllowedAddresses,
  startEgressPolicyProxy,
} from "../src/egressPolicy.ts";
import { createProtocolHandlers } from "../src/main.ts";
import { StdioProtocolServer, type ProtocolResponse } from "../src/protocol.ts";
import { createManager } from "./fakeBrowserFixture.ts";

let generation = 0;
const install = (agentAccess: boolean, blockedBrowserHosts: string[]) =>
  installAgentBrowserPolicy({ generation: ++generation, agentAccess, blockedBrowserHosts });

afterEach(() => {
  install(true, []);
});

/** SOCKS5 CONNECT by domain name; resolves with the reply code (0 = connected). */
function socksConnect(proxyPort: number, host: string, port: number): Promise<number> {
  return new Promise((resolve, reject) => {
    const socket = NodeNet.connect(proxyPort, "127.0.0.1");
    let greeted = false;
    socket.once("error", reject);
    socket.once("connect", () => socket.write(Buffer.from([5, 1, 0])));
    socket.on("data", (chunk: Buffer) => {
      if (!greeted) {
        greeted = true;
        const name = Buffer.from(host, "latin1");
        const req = Buffer.alloc(7 + name.length);
        req.set([5, 1, 0, 3, name.length], 0);
        name.copy(req, 5);
        req.writeUInt16BE(port, 5 + name.length);
        socket.write(req);
        return;
      }
      resolve(chunk[1] ?? -1);
      socket.destroy();
    });
  });
}

describe("agent browser policy in the browser-helper egress guard", () => {
  it("refuses a blocked host and its subdomains on navigation, subrequests and WebSockets", () => {
    expect(isAllowedNavigationUrl("https://example.com/")).toBe(true);
    install(true, ["example.com"]);
    expect(isAllowedNavigationUrl("https://example.com/")).toBe(false);
    expect(isAllowedNavigationUrl("https://WWW.Example.com.:8443/a")).toBe(false);
    expect(isAllowedSubrequest("https://cdn.example.com/x.js", "https://other.org/")).toBe(false);
    expect(isAllowedSubrequest("wss://live.example.com/socket", "https://other.org/")).toBe(false);
    expect(isAllowedEgressHost("api.example.com")).toBe(false);
    expect(isAllowedNavigationUrl("https://notexample.com/")).toBe(true);
    expect(isAllowedNavigationUrl("https://example.com.evil.net/")).toBe(true);
  });

  it("matches IP literals exactly, including IPv6 in any spelling", () => {
    install(true, ["93.184.216.34", "[2606:4700::1111]"]);
    expect(isAllowedNavigationUrl("http://93.184.216.34:8080/")).toBe(false);
    expect(isAllowedNavigationUrl("http://93.184.216.35/")).toBe(true);
    expect(isAllowedEgressHost("2606:4700:0:0:0:0:0:1111")).toBe(false);
  });

  it("refuses every agent request while agent browser access is off", async () => {
    install(false, []);
    expect(isAllowedNavigationUrl("https://example.org/")).toBe(false);
    expect(isAllowedSubrequest("https://example.org/a.png", "https://example.org/")).toBe(false);
    expect(await resolveAllowedAddresses("example.org", { lookup: async () => [{ address: "93.184.216.34", family: 4 }] })).toBeNull();
  });

  it("the SOCKS5 proxy refuses a blocked domain before any DNS lookup, and follows a later change at once", async () => {
    let lookups = 0;
    const proxy = await startEgressPolicyProxy({
      lookup: async () => {
        lookups += 1;
        // A metadata address: once the policy lets the name through, the proxy's own IP rule refuses it right after
        // the lookup, so the test never dials out.
        return [{ address: "169.254.169.254", family: 4 }];
      },
    });
    try {
      install(true, ["blocked.test"]);
      expect(await socksConnect(proxy.port, "ws.blocked.test", 443)).toBe(2);
      expect(lookups).toBe(0);
      install(true, []);
      expect(await socksConnect(proxy.port, "ws.blocked.test", 443)).toBe(2);
      expect(lookups).toBe(1);
    } finally {
      await proxy.close();
    }
  });
});

describe("agent browser policy over the helper protocol", () => {
  function wired() {
    const { manager, harness } = createManager();
    const frames: ProtocolResponse[] = [];
    const server = new StdioProtocolServer({
      handlers: createProtocolHandlers(manager),
      writeFrame: (line) => frames.push(JSON.parse(line) as ProtocolResponse),
    });
    const send = async (payload: Record<string, unknown>) => {
      server.pushChunk(Buffer.from(`${JSON.stringify(payload)}\n`, "utf8"));
      await server.drain();
      return frames.find((frame) => frame.id === payload["id"]);
    };
    return { manager, harness, send };
  }
  const policy = (agentAccess: boolean, blockedBrowserHosts: string[]) => ({
    generation: ++generation,
    agentAccess,
    blockedBrowserHosts,
  });

  it("initialize lists blocked_browser_hosts; a tab_request without a valid policy is refused and changes nothing", async () => {
    const { manager, send } = wired();
    try {
      const init = await send({ id: 1, method: "initialize", params: {} });
      expect((init as { result: { capabilities: string[] } }).result.capabilities).toContain("blocked_browser_hosts");
      install(true, ["example.com"]);
      for (const [id, browserPolicy] of [
        [2, undefined],
        [3, { generation: 99, agentAccess: true, blockedBrowserHosts: ["http://x"] }],
        [4, { generation: 99, agentAccess: true, blockedBrowserHosts: [], extra: 1 }],
      ] as const) {
        const reply = await send({
          id,
          method: "tab_request",
          params: { id: `r${id}`, threadKey: "env:t1", request: { op: "list_tabs" }, ...(browserPolicy ? { browserPolicy } : {}) },
        });
        expect((reply as { error: { code: string } }).error.code).toBe("bad_request");
      }
      expect(isAllowedNavigationUrl("https://example.com/")).toBe(false);
    } finally {
      await manager.shutdown();
    }
  });

  it("set_policy closes an open tab on a newly blocked host, and agent access off closes every tab", async () => {
    const { manager, send } = wired();
    try {
      const openPolicy = policy(true, []);
      const open = (id: number, url: string) =>
        send({ id, method: "tab_request", params: { id: `open-${id}`, threadKey: "env:t1", browserPolicy: openPolicy, request: { op: "open", url } } });
      await open(1, "https://news.example.com/");
      await open(2, "https://other.org/");
      expect(manager.openTabCount).toBe(2);

      const blocked = await send({ id: 3, method: "set_policy", params: policy(true, ["example.com"]) });
      expect((blocked as { result: unknown }).result).toEqual({ installed: true, closedTabs: 1 });
      expect(manager.openTabCount).toBe(1);

      const stale = await send({ id: 4, method: "set_policy", params: { ...openPolicy } });
      expect((stale as { result: unknown }).result).toEqual({ installed: false, closedTabs: 0 });
      expect(isAllowedNavigationUrl("https://example.com/")).toBe(false);

      const off = await send({ id: 5, method: "set_policy", params: policy(false, ["example.com"]) });
      expect((off as { result: unknown }).result).toEqual({ installed: true, closedTabs: 1 });
      expect(manager.openTabCount).toBe(0);
    } finally {
      await manager.shutdown();
    }
  });
});
