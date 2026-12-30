// @vitest-environment jsdom
// Settings > Memory on another machine of the fleet: with host_status.remoteMemory the full page opens that machine's
// memory (status feed, files, history, dreams, maintenance) through its host; an older home host keeps the
// "run directly on" notice and sends no memory frame for that machine.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { FakeMemory, type MemoryCommandFrame } from "../../host/fakeMemory.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import { SETTINGS_MEMORY_PATH } from "../SettingsMode.tsx";
import { DEFAULT_HOST_SETTINGS } from "../scopedHostSettings.ts";
import { SettingsScopeProvider } from "../settingsScope.tsx";
import { MemorySettingsMain } from "../MemorySettingsPage.tsx";
import { RemoteMemoryClient } from "../../host/remoteMemoryClient.ts";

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

function makeHost(remoteMemory: boolean) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  // Mac B's memory store.
  const macB = new FakeMemory("memory", { emit: (frame) => queueMicrotask(() => emit(frame)), now: () => "2026-12-08T00:00:00.000Z" });
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      const machine = (frame as { machine?: MachineRef }).machine;
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
          ...(remoteMemory ? { remoteMemory: true } : {}),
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
      if (frame.type === "subscribe_settings") {
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId, settings: DEFAULT_HOST_SETTINGS, externalMcpInjectionEnabled: true,
          ...(machine ? { machine: MAC_B } : {}),
        } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_memory" && machine?.nodeId === MAC_B.nodeId) {
        macB.subscribe(frame.subId);
        return;
      }
      const reqId = (frame as { reqId?: string }).reqId;
      if (reqId && frame.type.startsWith("memory_") && machine?.nodeId === MAC_B.nodeId) {
        const result = macB.handleCommand(frame as unknown as MemoryCommandFrame);
        queueMicrotask(() => emit({ ...result, reqId } as HostFrame));
      }
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(client: HostClient, transport: Transport) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
      children: createElement(SettingsScopeProvider, {
        pathname: SETTINGS_MEMORY_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {},
        children: createElement(MemorySettingsMain),
      }),
    } as never));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

const forMacB = (sent: ClientFrame[]) =>
  sent.filter((f) => (f.type === "subscribe_memory" || f.type.startsWith("memory_")) && (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId);

describe("Settings > Memory on another machine", () => {
  it("opens Mac B's memory from this window: its status feed and files come from Mac B", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-memory-remote-only]")).toBeNull();
    const types = new Set(forMacB(sent).map((f) => f.type));
    expect(types.has("subscribe_memory")).toBe(true);
    expect(types.has("memory_list_files")).toBe(true);
    // Nothing went to this machine's memory.
    expect(sent.filter((f) => f.type.startsWith("memory_") && !(f as { machine?: MachineRef }).machine)).toHaveLength(0);
  });

  it("an older home host keeps the notice for Mac B and sends no memory frame for it", async () => {
    const { client, transport, sent } = makeHost(false);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-memory-remote-only]")).not.toBeNull();
    expect(forMacB(sent)).toHaveLength(0);
    const direct = await client.command({ type: "memory_list_files", machine: MAC_B } as never);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
  });

  it("scopes memory commands to Mac B and refuses anything else instead of running it on this machine", async () => {
    const { client, transport, sent } = makeHost(true);
    const remote = new RemoteMemoryClient(client, transport, MAC_B);
    const before = sent.length;
    const bot = await remote.command({ type: "update_bot", botId: "bot-1", excludeSharedMemory: true } as never);
    expect(bot.ok).toBe(false);
    expect(sent.length).toBe(before);
    void remote.command({ type: "memory_list_files" } as never);
    await flush();
    const listed = sent.slice(before).find((f) => f.type === "memory_list_files") as { machine?: MachineRef } | undefined;
    expect(listed?.machine).toEqual(MAC_B);
    remote.close();
    client.close();
  });
});
