// @vitest-environment jsdom
// Settings > Security & System on another machine of the fleet: with host_status.remoteSecrets the Secrets tab manages that
// machine's vault through its host (secret frames with machine); OS permissions point to Computer use there; an older home
// host shows a notice for that machine and sends no secret frame for it.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { SecuritySystemSettingsMain } from "./SecuritySystemSettingsPage.tsx";
import { SETTINGS_SECURITY_SYSTEM_PATH, type SecuritySystemTab } from "./SettingsMode.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({
  matches: false, media: query, onchange: null,
  addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const flush = async () => { for (let i = 0; i < 30; i += 1) await Promise.resolve(); };

function makeHost(remoteSecrets: boolean) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  // Mac B's vault (metadata only).
  const macB = [{ id: "sec_b1", name: "DEPLOY_KEY_ON_MAC_B", scope: { kind: "global" }, createdAt: "2026-12-08T00:00:00.000Z", source: "manual" }];
  const reply = (reqId: string, value: Record<string, unknown>) =>
    queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame));
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      const machine = (frame as { machine?: MachineRef }).machine;
      const reqId = (frame as { reqId?: string }).reqId ?? "";
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true, secrets: true,
          ...(remoteSecrets ? { remoteSecrets: true } : {}),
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
      if (frame.type === "list_secrets" && !machine) reply(reqId, { secrets: [] });
      if (machine?.nodeId !== MAC_B.nodeId) return;
      if (frame.type === "list_secrets") reply(reqId, { secrets: macB });
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  const setState = (state: ConnectionState) => { Object.assign(transport, { state }); for (const cb of [...stateCbs]) cb(state); };
  return { client, transport, sent, setState };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(client: HostClient, transport: Transport, tab: SecuritySystemTab = "secrets", machineId: string | null = MAC_B.nodeId) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
      children: createElement(SettingsScopeProvider, {
        pathname: SETTINGS_SECURITY_SYSTEM_PATH, tab, selectedMachineId: machineId, onSelectMachine: () => {},
        children: <SecuritySystemSettingsMain tab={tab} onOpenComputerUse={() => {}} />,
      }),
    } as never));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

const forMacB = (sent: ClientFrame[]) => sent.filter((f) => (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId);

const forMacB2 = (sent: ClientFrame[]) => sent.filter((f) => f.type.endsWith("_secret") || f.type === "list_secrets");

describe("Settings > Security & System on another machine", () => {
  it("opens Mac B's secrets from this window: the list comes from Mac B, never from this machine", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = await mount(client, transport);
    await act(async () => { await new Promise((r) => setTimeout(r, 50)); await flush(); });
    expect(container.querySelector("[data-secrets-remote-unavailable]")).toBeNull();
    expect(container.querySelector("[data-secrets-remote-on]")?.textContent).toContain("Mac B");
    expect(container.textContent).toContain("DEPLOY_KEY_ON_MAC_B");
    const secretFrames = forMacB2(sent);
    expect(secretFrames.length).toBeGreaterThan(0);
    expect(secretFrames.every((f) => (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId)).toBe(true);
  });

  it("an older home host shows a notice for Mac B and sends no secret frame", async () => {
    const { client, transport, sent } = makeHost(false);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-secrets-remote-unavailable]")?.textContent).toContain("Mac B");
    expect(forMacB2(sent)).toHaveLength(0);
    const direct = await client.command({ type: "list_secrets", machine: MAC_B } as never);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
  });

  it.each([["this machine", MAC_A.nodeId], ["Mac B", MAC_B.nodeId]])("a short drop leaves the New secret form of %s and its value alone", async (_name, machineId) => {
    const { client, transport, setState } = makeHost(true);
    const container = await mount(client, transport, "secrets", machineId);
    const press = (label: string) => act(async () => { [...container.querySelectorAll("button")].find((b) => b.textContent === label)?.click(); });
    await vi.waitFor(async () => { await press("Add secret"); expect(container.querySelector('input[name="secretName"]')).not.toBeNull(); });
    const type = (selector: string, value: string) => act(async () => {
      const input = container.querySelector<HTMLInputElement>(selector)!;
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await type('input[name="secretName"]', "DEPLOY_KEY");
    const value = () => container.querySelector<HTMLInputElement>('input[type="password"]');
    await type('input[type="password"]', "s3cret");
    const before = value();
    await act(async () => { setState("closed"); await flush(); });
    expect(value()).toBe(before);
    await act(async () => { setState("open"); await flush(); });
    expect(value()).toBe(before);
    expect(value()?.value).toBe("s3cret");
    // Leaving closes the form: its name comes back with it, the value never does.
    await act(async () => { container.querySelector<HTMLButtonElement>('[role="dialog"] [aria-label="Close"]')!.click(); });
    expect(value()).toBeNull();
    await press("Add secret");
    expect(container.querySelector<HTMLInputElement>('input[name="secretName"]')?.value).toBe("DEPLOY_KEY");
    expect(value()?.value).toBe("");
  });

  it("shows this app's missing browser sandbox on this machine's page, never on Mac B's", async () => {
    const getChromiumSandboxStatus = async () => ({ sandboxed: false, helper: "ready", lostInUpdate: false, fixCommand: null });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "linux", getChromiumSandboxStatus } });
    try {
      const other = makeHost(true);
      expect((await mount(other.client, other.transport)).querySelector("[data-chromium-sandbox]")).toBeNull();
      const own = makeHost(true);
      const container = await mount(own.client, own.transport, "secrets", MAC_A.nodeId);
      expect(container.querySelector("[data-chromium-sandbox]")?.textContent).toContain("The browser sandbox is off");
    } finally {
      delete window.goat2Desktop;
    }
  });

  it("points Mac B's OS permissions to Computer use there", async () => {
    const { client, transport } = makeHost(true);
    const os = await mount(client, transport, "os-permissions");
    expect(os.querySelector("[data-os-permissions-remote]")?.textContent).toContain("Mac B");
  });

  it("reads Mac B's always-allowed actions from Mac B and leaves revoking to it", async () => {
    const grant = { grantId: "g1", accountId: "me", connectorId: "gmail", action: "send_email", recipientOrTarget: "team", createdAtMs: 1 };
    const fetched = vi.fn(async (_url: string) => new Response(JSON.stringify({ connectors: [], standingGrants: [grant] })));
    vi.stubGlobal("fetch", fetched);
    try {
      const { client, transport } = makeHost(true);
      const container = await mount(client, transport, "agent-approvals");
      await vi.waitFor(async () => {
        await act(async () => { await flush(); });
        expect(container.querySelector('[data-approval-standing="g1"]')).not.toBeNull();
      });
      expect(fetched.mock.calls.every(([url]) => !url.includes("/api/connectors/") || url.includes("?machine=" + MAC_B.nodeId))).toBe(true);
      expect(container.querySelector("[data-approval-revoke]")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it.each([["secrets", true], ["agent-approvals", true], ["os-permissions", true], ["developer", false], ["about", false]] as const)(
    "%s offers the machine picker only when the tab follows the machine",
    async (tab, offered) => {
      const { client, transport } = makeHost(true);
      const container = await mount(client, transport, tab);
      // The tab itself is on screen, so a missing picker is a decision and not an empty page.
      await vi.waitFor(async () => {
        await act(async () => { await flush(); });
        expect(container.querySelector('[data-settings-tab="' + tab + '"]')?.getAttribute("aria-selected")).toBe("true");
      });
      expect(container.querySelector("[data-settings-scope-sentence]") !== null).toBe(offered);
    },
  );

  it("rebinds RemoteSecrets to the new host client when HostProvider swaps clients", async () => {
    const hostA = makeHost(true);
    const hostB = makeHost(true);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mounted.push(async () => {
      await act(async () => { root.unmount(); });
      container.remove();
      hostA.client.close();
      hostB.client.close();
    });

    const renderHost = async (host: ReturnType<typeof makeHost>) => {
      await act(async () => {
        root.render(createElement(HostProvider, {
          value: { client: host.client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => host.transport.send(f), transport: host.transport, rawTransport: host.transport },
          children: createElement(SettingsScopeProvider, {
            pathname: SETTINGS_SECURITY_SYSTEM_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {},
            children: <SecuritySystemSettingsMain tab="secrets" onOpenComputerUse={() => {}} />,
          }),
        } as never));
        await flush();
      });
      await act(async () => { await flush(); });
    };

    await renderHost(hostA);
    expect(forMacB2(hostA.sent).length).toBeGreaterThan(0);

    await renderHost(hostB);
    expect(forMacB2(hostB.sent).length).toBeGreaterThan(0);
  });
});
