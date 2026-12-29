// @vitest-environment jsdom
// Fleet > Routing of another machine of the fleet (its Remote MCP Connect here; its proxy routing in the section test). With host_status.remoteFleetRouting, choosing that
// machine reads and changes its Remote MCP Connect through this host (fleet_routing with machine); an older home host shows
// a notice for it and sends nothing.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { RoutingMachineScope } from "./RoutingMachineScope.tsx";
import { TailscaleProxyRoutingSection } from "./TailscaleProxyRoutingSection.tsx";
import { __resetFleetRuntimeStoreForTests } from "./fleetRuntimeClient.ts";
import { __resetRemoteMcpStoreForTests, disconnectAndRevokeAllRemoteMcp } from "./remoteMcpClient.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const flush = async () => { for (let i = 0; i < 30; i += 1) await Promise.resolve(); };
const B_RUNTIME = {
  managedRelay: { allowProxy: false, endpoint: "https://relay.trygoat.ai" },
  tailscale: { state: "running", statusReason: "running", tailnetIpv4: "100.101.102.103", magicDnsName: "mac-b.tail1234.ts.net", httpsServeEnabled: false, proxyRoutingEnabled: true },
  openCodex: { tier: "primary", role: "home", healthy: true, envIsolated: true },
  cliProxy: { tier: "secondary", enabled: false, configured: false, endpoint: null, routeClass: "none", healthy: null },
};
const B_STATUS = { enabled: true, state: "connected", gatewayUrl: "https://mcp.trygoat.ai", mcpEndpoint: "https://mcp.trygoat.ai/m/node-mac-b/mcp", defaultScope: "mcp:read", encryptionNotice: "tls_not_e2ee", grants: [] };

function makeHost(remoteFleetRouting: boolean, opts: { readonly hold?: boolean } = {}) {
  const held: Array<() => void> = [];
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      const reqId = (frame as { reqId?: string }).reqId ?? "";
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
          ...(remoteFleetRouting ? { remoteFleetRouting: true } : {}),
        } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet_summary") {
        queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet") {
        queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: FLEET }));
        return;
      }
      if (frame.type === "fleet_routing" && (frame as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId) {
        const kind = (frame as { request?: { kind?: string } }).request?.kind;
        const value = kind === "runtimeStatus" || kind === "routingSettings" ? B_RUNTIME : B_STATUS;
        const answer = () => emit({ type: "command_result", reqId, ok: true, value: { fleetRouting: value } } as unknown as HostFrame);
        if (opts.hold) held.push(answer);
        else queueMicrotask(answer);
      }
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent, emit, held };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const end of mounted.splice(0)) await end();
  __resetRemoteMcpStoreForTests({ config: null });
  __resetFleetRuntimeStoreForTests({ config: null });
});

async function mountAndPickB(remoteFleetRouting: boolean, opts: { readonly hold?: boolean; readonly homeFetch?: typeof fetch; readonly section?: boolean } = {}) {
  // This host's own Remote MCP routes are not reachable in the test: only Mac B answers.
  __resetRemoteMcpStoreForTests(opts.homeFetch ? { config: { baseUrl: "http://home.test", token: "t" }, fetchImpl: opts.homeFetch } : { config: null });
  const { client, transport, sent, emit, held } = makeHost(remoteFleetRouting, opts);
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
      children: opts.section
        ? createElement(TailscaleProxyRoutingSection, { isRemoteSession: false })
        : createElement(RoutingMachineScope, { isRemoteSession: false, render: (band: unknown) => band as never }),
    } as never));
    await flush();
  });
  const select = container.querySelector<HTMLSelectElement>("[data-routing-machine]");
  expect(select).not.toBeNull();
  await act(async () => {
    select!.value = MAC_B.nodeId;
    select!.dispatchEvent(new Event("change", { bubbles: true }));
    await flush();
  });
  await act(async () => { await new Promise((r) => setTimeout(r, 20)); await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return { container, sent, emit, held, select: select! };
}

describe("Fleet > Routing: Remote MCP Connect on another machine", () => {
  it("reads Mac B's Remote MCP Connect through this host when Mac B is chosen", async () => {
    const { container, sent } = await mountAndPickB(true);
    expect(container.querySelector("[data-routing-on]")?.textContent).toContain("Mac B");
    const routed = sent.filter((f) => f.type === "fleet_routing");
    expect(routed.length).toBeGreaterThan(0);
    expect(routed.every((f) => (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId)).toBe(true);
    expect(container.textContent).toContain("node-mac-b");
  });

  it("keeps Mac B chosen (as unavailable) when it drops out of the fleet list, never showing this machine's controls", async () => {
    const { container, emit, sent } = await mountAndPickB(true);
    const fleetSub = (sent.find((f) => f.type === "subscribe_fleet") as { subId: string }).subId;
    await act(async () => {
      emit({ type: "fleet", subId: fleetSub, snapshot: { machines: [FLEET.machines[0]!] } } as unknown as HostFrame);
      await flush();
    });
    expect(container.querySelector("[data-routing-unavailable]")).not.toBeNull();
    expect(container.querySelector("[data-routing-on]")).toBeNull();
    expect(container.textContent).not.toContain("Create Client Token");
  });

  it("sends an action taken after Mac B is gone nowhere, never to this host", async () => {
    const homeFetch = vi.fn(async () => new Response("{}", { status: 200 }));
    const { emit, sent } = await mountAndPickB(true, { homeFetch: homeFetch as unknown as typeof fetch });
    const fleetSub = (sent.find((f) => f.type === "subscribe_fleet") as { subId: string }).subId;
    await act(async () => {
      emit({ type: "fleet", subId: fleetSub, snapshot: { machines: [FLEET.machines[0]!] } } as unknown as HostFrame);
      await flush();
    });
    homeFetch.mockClear();
    await disconnectAndRevokeAllRemoteMcp().catch(() => {});
    expect(homeFetch).not.toHaveBeenCalled();
  });

  it("drops Mac B's late answer once this machine is chosen again", async () => {
    const { container, held, select } = await mountAndPickB(true, { hold: true });
    await act(async () => {
      select.value = "";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await flush();
    });
    await act(async () => { for (const answer of held.splice(0)) answer(); await flush(); });
    expect(container.textContent).not.toContain("node-mac-b");
  });

  it("reads Mac B's proxy routing in the whole Routing section when Mac B is chosen", async () => {
    __resetFleetRuntimeStoreForTests({ config: null });
    const { container, sent } = await mountAndPickB(true, { section: true });
    const runtime = sent.filter((f) => f.type === "fleet_routing" && (f as { request?: { kind?: string } }).request?.kind === "runtimeStatus");
    expect(runtime.length).toBeGreaterThan(0);
    expect(runtime.every((f) => (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId)).toBe(true);
    expect(container.textContent).toContain("mac-b.tail1234.ts.net");
  });

  it("an older home host shows a notice for Mac B and sends nothing for it", async () => {
    const { container, sent } = await mountAndPickB(false);
    expect(container.querySelector("[data-routing-unavailable]")?.textContent).toContain("Mac B");
    expect(sent.filter((f) => f.type === "fleet_routing")).toHaveLength(0);
  });
});
