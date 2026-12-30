// @vitest-environment jsdom
// Settings > Computer use on another machine of the fleet: with host_status.remoteComputerUse the page reads that
// machine's permissions, helper and readiness and its threads' always-allowed apps there; granting stays at its
// screen. An older home host keeps the "managed directly on" notice and sends nothing for it.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, ComputerUsePermissions, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const B_PERMISSIONS: ComputerUsePermissions = {
  platform: "macos",
  state: "ready",
  accessibility: "granted",
  screenRecording: "granted",
  nextStep: null,
  panes: {
    accessibility: { url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility", name: "Accessibility" },
    screenRecording: { url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture", name: "Screen Recording" },
  },
  grantee: { name: "GOAT Computer Use", bundleId: "si.goat.desktop.nightly.computer-use" },
  checkedAt: 1730000000000,
};

const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };

function makeHost(remoteComputerUse: boolean) {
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
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
          ...(remoteComputerUse ? { remoteComputerUse: true } : {}),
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
        const remote = "machine" in frame && frame.machine;
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId, settings: DEFAULT_HOST_SETTINGS, externalMcpInjectionEnabled: true,
          ...(remote ? { machine: MAC_B } : {}),
        } as unknown as HostFrame));
        return;
      }
      const reqId = (frame as { reqId?: string }).reqId;
      if (reqId && frame.type === "computer_use_permissions" && (frame as { machine?: MachineRef }).machine) {
        queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value: { computerUsePermissions: B_PERMISSIONS } } as unknown as HostFrame));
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
        pathname: SETTINGS_COMPUTER_USE_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {},
        children: createElement(ComputerUseSettingsMain),
      }),
    } as never));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

const forMacB = (sent: ClientFrame[], type: string) =>
  sent.filter((f) => f.type === type && (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId);

describe("Settings > Computer use on another machine", () => {
  it("reads Mac B's permissions from this window and says granting happens on Mac B", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-cua-remote-only]")).toBeNull();
    expect(forMacB(sent, "computer_use_permissions").length).toBeGreaterThan(0);
    expect(container.querySelector("[data-cua-remote-grant-note]")?.textContent).toContain("Grant permissions on Mac B");
    expect(container.querySelector("[data-cua-helper-card]")).not.toBeNull();
    expect(container.textContent).toContain("GOAT Computer Use");
  });

  it("an older home host keeps the notice for Mac B and sends nothing for it", async () => {
    const { client, transport, sent } = makeHost(false);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-cua-remote-only]")).not.toBeNull();
    expect(forMacB(sent, "computer_use_permissions")).toHaveLength(0);
    const direct = await client.command({ type: "computer_use_permissions", machine: MAC_B } as never);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
    expect(forMacB(sent, "computer_use_permissions")).toHaveLength(0);
  });
});
