// @vitest-environment jsdom
// Settings > Computer use > Remote live access (S3 of the 2026-12-09 opt-out): the card reads the chosen machine's
// remoteLiveAccess, writes one surface per choice (with machine for another one), and says plainly when that machine or
// this app's host is too old to apply it (no remoteLiveAccess key on its settings, or remote_outdated on a write).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, HostSettings, MachineRef } from "@goat2/contracts-rs";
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
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-09T00:00:00.000Z" }, cached: false },
  ],
};

/** Settings as a host from before live access sends them: no remoteLiveAccess key at all. */
function olderSettings(): HostSettings {
  const { remoteLiveAccess: _dropped, ...rest } = DEFAULT_HOST_SETTINGS;
  return rest as HostSettings;
}

const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };

interface HostSetup {
  readonly local?: HostSettings;
  readonly remote?: HostSettings;
  readonly updateError?: { readonly reason: string; readonly message: string };
  /** Hold update_settings answers until release() runs. */
  readonly holdUpdates?: boolean;
  /** Never answer the other machine's settings subscription (its settings stay unknown). */
  readonly withholdRemoteSettings?: boolean;
}

function makeHost(setup: HostSetup = {}) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const held: Array<() => void> = [];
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
          pressure: { level: "ok", since: "2026-12-09T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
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
        if (remote && setup.withholdRemoteSettings) return;
        const settings = remote ? setup.remote ?? DEFAULT_HOST_SETTINGS : setup.local ?? DEFAULT_HOST_SETTINGS;
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId, settings, externalMcpInjectionEnabled: true,
          ...(remote ? { machine: MAC_B } : {}),
        } as unknown as HostFrame));
        return;
      }
      const reqId = (frame as { reqId?: string }).reqId;
      if (reqId && frame.type === "update_settings") {
        const error = setup.updateError;
        const answer = () => emit((error
          ? { type: "command_result", reqId, ok: false, error: { code: "failed_precondition", reason: error.reason, message: error.message, retryable: false } }
          : { type: "command_result", reqId, ok: true, value: {} }) as unknown as HostFrame);
        if (setup.holdUpdates) held.push(answer); else queueMicrotask(answer);
      }
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent, release: () => { for (const answer of held.splice(0)) answer(); } };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(host: ReturnType<typeof makeHost>, selectedMachineId: string | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = (selection: string | null) =>
    root.render(createElement(HostProvider, {
      value: { client: host.client, now: () => new Date("2026-12-09T00:00:00.000Z"), send: (f: ClientFrame) => host.transport.send(f), transport: host.transport, rawTransport: host.transport },
      children: createElement(SettingsScopeProvider, {
        pathname: SETTINGS_COMPUTER_USE_PATH, selectedMachineId: selection, onSelectMachine: () => {},
        children: createElement(ComputerUseSettingsMain),
      }),
    } as never));
  await act(async () => {
    render(selectedMachineId);
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); host.client.close(); });
  const select = async (selection: string | null) => {
    await act(async () => { render(selection); await flush(); });
    await act(async () => { await flush(); });
  };
  return Object.assign(container, { select });
}

const card = (c: HTMLElement) => c.querySelector<HTMLElement>("[data-live-access-card]");
const option = (c: HTMLElement, surface: string, mode: string) =>
  c.querySelector<HTMLButtonElement>(`[data-live-access-surface="${surface}"] [data-live-access-option="${mode}"]`);
const updates = (sent: ClientFrame[]) =>
  sent.filter((f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings");

async function click(el: HTMLElement | null) {
  expect(el).not.toBeNull();
  await act(async () => { el?.click(); await flush(); });
  await act(async () => { await flush(); });
}

describe("Settings > Computer use > Remote live access", () => {
  it("shows another machine's levels and changes one surface there", async () => {
    const host = makeHost({ remote: { ...DEFAULT_HOST_SETTINGS, remoteLiveAccess: { devices: "control", desktop: "view", browser: "control" } } });
    const container = await mount(host, MAC_B.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("ready");
    expect(container.querySelectorAll("[data-live-access-card] [role=radiogroup]")).toHaveLength(3);
    expect(option(container, "desktop", "view")?.getAttribute("aria-checked")).toBe("true");
    expect(option(container, "devices", "control")?.getAttribute("aria-checked")).toBe("true");

    await click(option(container, "browser", "off"));
    const sent = updates(host.sent);
    expect(sent).toHaveLength(1);
    expect(sent[0]?.remoteLiveAccess).toEqual({ browser: "off" });
    expect(sent[0]?.machine?.nodeId).toBe(MAC_B.nodeId);
    expect(option(container, "browser", "off")?.getAttribute("aria-checked")).toBe("true");
  });

  it("changes this machine without naming a machine", async () => {
    const host = makeHost();
    const container = await mount(host, MAC_A.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("ready");
    await click(option(container, "devices", "view"));
    const sent = updates(host.sent);
    expect(sent).toHaveLength(1);
    expect(sent[0]?.remoteLiveAccess).toEqual({ devices: "view" });
    expect(sent[0]?.machine).toBeUndefined();
  });

  it("an older machine (no remoteLiveAccess on its settings) is read only, says so and is sent nothing", async () => {
    const host = makeHost({ remote: olderSettings() });
    const container = await mount(host, MAC_B.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("target_outdated");
    expect(container.querySelector("[data-live-access-notice=target_outdated]")?.textContent).toContain("Mac B runs an older GOAT 2");
    expect(option(container, "desktop", "off")?.disabled).toBe(true);
    await click(option(container, "desktop", "off"));
    expect(updates(host.sent)).toHaveLength(0);
  });

  it("an older host for this app is read only for another machine and asks to update it first", async () => {
    const host = makeHost({ local: olderSettings() });
    const container = await mount(host, MAC_B.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("home_outdated");
    expect(container.querySelector("[data-live-access-notice=home_outdated]")?.textContent).toContain("Update the GOAT 2 host this app is connected to");
    await click(option(container, "browser", "view"));
    expect(updates(host.sent)).toHaveLength(0);
  });

  it("a write answered remote_outdated turns the card read only with the outdated notice", async () => {
    const host = makeHost({ updateError: { reason: "remote_outdated", message: "Mac B runs an older GOAT 2" } });
    const container = await mount(host, MAC_B.nodeId);
    await click(option(container, "desktop", "view"));
    expect(updates(host.sent)).toHaveLength(1);
    expect(card(container)?.dataset.liveAccessSupport).toBe("target_outdated");
    expect(option(container, "desktop", "control")?.getAttribute("aria-checked")).toBe("true");
    expect(option(container, "desktop", "off")?.disabled).toBe(true);
  });

  it("All environments is read only and asks for one machine", async () => {
    const host = makeHost();
    // With two machines and nothing chosen, Settings acts on All environments.
    const container = await mount(host, null);
    expect(card(container)?.dataset.liveAccessSupport).toBe("all_environments");
    expect(container.querySelector("[data-live-access-notice=all_environments]")?.textContent).toContain("Choose one machine above");
    await click(option(container, "browser", "off"));
    expect(updates(host.sent)).toHaveLength(0);
  });

  it("a save that answers after the machine changed leaves the new machine's levels alone", async () => {
    const host = makeHost({ holdUpdates: true });
    const container = await mount(host, MAC_B.nodeId);
    await click(option(container, "desktop", "off"));
    expect(updates(host.sent)[0]?.machine?.nodeId).toBe(MAC_B.nodeId);
    await container.select(MAC_A.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("ready");
    await act(async () => { host.release(); await flush(); });
    await act(async () => { await flush(); });
    expect(option(container, "desktop", "control")?.getAttribute("aria-checked")).toBe("true");
    expect(option(container, "desktop", "off")?.getAttribute("aria-checked")).toBe("false");
  });

  it("checks no level until the machine's settings arrive", async () => {
    const host = makeHost({ withholdRemoteSettings: true });
    const container = await mount(host, MAC_B.nodeId);
    expect(card(container)?.dataset.liveAccessSupport).toBe("loading");
    expect(container.querySelectorAll('[data-live-access-card] [aria-checked="true"]')).toHaveLength(0);
    expect(option(container, "desktop", "off")?.tabIndex).toBe(0);
  });
});
