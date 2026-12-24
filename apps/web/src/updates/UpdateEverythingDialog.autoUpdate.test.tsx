// @vitest-environment jsdom
// What a person sees of automatic updates in the Update dialog: this machine's switches, and each
// machine's last automatic-update result under its name.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "../generalSettingsHost.ts";
import { V1I18n } from "../i18n.tsx";
import { SettingsScopeProvider } from "../settings/settingsScope.tsx";
import { AutoUpdateDesktopSync } from "./AutoUpdateDesktopSync.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: Array<Readonly<Record<string, unknown>>> = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as Readonly<Record<string, unknown>>); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(frame: unknown) { for (const cb of this.frames) cb(frame as HostFrame); }
  last(type: string) { return this.sent.filter((f) => f["type"] === type).at(-1); }
  replyToLastCheck(value: unknown) {
    const reqId = this.last("fleet_update_check")?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a fleet_update_check frame");
    this.emit({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
  replySettings(settings: unknown) {
    const subId = this.last("subscribe_settings")?.["subId"];
    if (typeof subId !== "string") throw new Error("expected a subscribe_settings frame");
    this.emit({ type: "settings", subId, settings });
  }
}

const runtime = (target: string, host: string, label: string, name: string, over: Record<string, unknown> = {}) => ({
  id: target + ":" + name, host, machineLabel: label, runtime: name,
  kind: name === "opencodex" ? "opencodex" : "provider_cli", openCodexRole: null,
  currentVersion: "1.0.0", availableVersion: "1.0.0", updateAvailable: false, selectable: false, reason: "up_to_date", ...over,
});
const check = (autoUpdate: unknown[]) => ({
  checkedAt: "2026-12-04T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [runtime("local", "local", "This Mac", "codex"), runtime("dev-cc01", "goat2-cc-01", "cc-01", "agy")],
  autoUpdate,
});
const updatedHere = {
  host: "local",
  state: { runtimes: true, servers: true, outcome: "updated", detail: "Codex 0.172.0 → 0.174.0", at: "2026-12-04T11:40:00.000Z" },
};
const failedThere = {
  host: "goat2-cc-01",
  state: { runtimes: true, servers: true, followsHome: "This Mac", outcome: "failed", detail: "Antigravity: npm ERR! network", at: "2026-12-04T11:41:00.000Z", nextAttemptAt: "2026-12-04T11:51:00.000Z" },
};

const cleanups: Array<() => void> = [];
beforeEach(() => {
  setWebLocaleForTest("en");
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class { observe() {} unobserve() {} disconnect() {} },
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  cleanups.push(() => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  });
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function openWith(value: unknown, settings: unknown = DEFAULT_HOST_SETTINGS, selectedMachineId: string | null = null) {
  const transport = new ScriptedTransport();
  let entries: OutboxEntry[] = [];
  const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
  const client = new HostClient(transport, { outbox, cache: null, demo: null });
  if (selectedMachineId) {
    vi.spyOn(client, "hasRemoteSettingsCapability").mockReturnValue(true);
    vi.spyOn(client, "watchRemoteSettingsCapability").mockImplementation((cb) => { cb(true); return () => {}; });
    vi.spyOn(client, "watchFleet").mockImplementation((cb) => {
      cb({ snapshot: {
        generatedAt: "2026-12-12T00:00:00Z", localNodeId: "local-node",
        summary: { total: 2, online: 2, offline: 0, running: 0, needsYou: 0, alerts: 0 },
        machines: ["local-node", selectedMachineId].map((nodeId, index) => ({
          status: { machine: { nodeId, name: nodeId }, state: "online", isLocal: index === 0 },
          work: { runningCount: 0, needsYouCount: 0, agents: [] }, alerts: [],
        })), relay: null,
      } as never, unavailable: null });
      return () => {};
    });
  }
  transport.setState("open");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <SettingsScopeProvider pathname="/settings/general" selectedMachineId={selectedMachineId} onSelectMachine={() => {}}>
            <UpdateEverythingDialog open={true} onOpenChange={() => {}} initialTab="runtimes" />
          </SettingsScopeProvider>
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(value); });
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  act(() => { transport.replySettings(settings); });
  await act(async () => { await Promise.resolve(); });
  return transport;
}

// Every runtime here is up to date: a machine whose automatic update failed is listed with the failure on
// its closed line; any other machine is named in the "up to date" list with its last result.
const header = (host: string) =>
  (document.querySelector('[data-fleet-machine="' + host + '"] [data-fleet-machine-header]') ??
    document.querySelector('[data-fleet-up-to-date-machine="' + host + '"]'))?.textContent ?? "";
const runtimesSwitch = () => {
  const el = document.querySelector<HTMLElement>("[data-fleet-auto-runtimes]");
  if (!el) throw new Error("expected the runtimes switch");
  return el;
};

describe("Automatic updates in the Update dialog", () => {
  it("shows each machine's last automatic-update result under its name", async () => {
    await openWith(check([updatedHere, failedThere]));

    expect(header("local")).toContain("Updated automatically at");
    expect(header("local")).toContain("Codex 0.172.0 → 0.174.0");
    expect(header("goat2-cc-01")).toContain("Automatic update failed: Antigravity: npm ERR! network");
    expect(header("goat2-cc-01")).toContain("retry at");
    expect(document.querySelector('[data-fleet-machine="goat2-cc-01"] [data-fleet-machine-header] [data-fleet-auto-update="failed"]')).not.toBeNull();
    expect(document.querySelector('[data-fleet-up-to-date-machine="local"]')).not.toBeNull();
  });

  it("turns this machine's automatic runtime updates off with one switch", async () => {
    const transport = await openWith(check([updatedHere]));

    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain("Automatic updates on this machine");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("true");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(false);
    act(() => { runtimesSwitch().click(); });

    const sent = transport.last("update_settings");
    expect(sent?.["automaticRuntimeUpdates"]).toBe(false);
    expect(sent?.["automaticServerUpdates"]).toBeUndefined();
  });

  it("uses the local settings feed even when a different machine is selected", async () => {
    const transport = await openWith(check([updatedHere]), DEFAULT_HOST_SETTINGS, "remote-node");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("true");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(false);
    act(() => { runtimesSwitch().click(); });
    expect(transport.last("update_settings")?.["automaticRuntimeUpdates"]).toBe(false);
  });

  it("shows a Child's runtime switch as its Home's, read-only, and keeps its server switch its own", async () => {
    const transport = await openWith(check([{
      host: "local",
      state: { runtimes: false, servers: true, followsHome: "mac-studio", outcome: "off", detail: "Automatic runtime updates are off (following mac-studio)" },
    }]));

    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain(
      "This machine follows mac-studio, its OpenCodex Home, for runtime updates.");
    expect(runtimesSwitch().getAttribute("aria-checked")).toBe("false");
    expect(runtimesSwitch().hasAttribute("data-disabled")).toBe(true);
    expect(header("local")).toContain("Automatic runtime updates are off (following mac-studio)");

    const serverSwitch = document.querySelector<HTMLElement>("[data-fleet-auto-servers]");
    expect(serverSwitch?.getAttribute("aria-checked")).toBe("true");
    expect(serverSwitch?.hasAttribute("data-disabled")).toBe(false);
    act(() => { serverSwitch?.click(); });
    expect(transport.last("update_settings")?.["automaticServerUpdates"]).toBe(false);
  });

  it("stops running threads for an update only after the person chose a time, and says what that does", async () => {
    const trigger = () => document.querySelector<HTMLElement>("[data-fleet-auto-window]");
    const hint = () => document.querySelector("[data-fleet-auto-window-hint]")?.textContent ?? null;
    const transport = await openWith(check([updatedHere]));
    expect(trigger()?.textContent).toContain("Wait until they finish");
    expect(hint()).toBeNull();
    await act(async () => { trigger()?.click(); await Promise.resolve(); });
    const four = [...document.querySelectorAll<HTMLElement>('[data-slot="select-item"]')].find((el) => el.textContent?.startsWith("Stop them from 04:00 AM"));
    expect(four?.textContent).toBe("Stop them from 04:00 AM to 05:00 AM");
    await act(async () => { four?.click(); await Promise.resolve(); });
    expect(transport.last("update_settings")?.["automaticUpdateWindow"]).toEqual({ startMinute: 240, endMinute: 300 });

    // One that is no full hour, set in the settings file, shows as it is.
    act(() => { transport.replySettings({ ...DEFAULT_HOST_SETTINGS, automaticUpdateWindow: { startMinute: 1410, endMinute: 30 } }); });
    expect(trigger()?.textContent).toContain("Stop them from 11:30 PM to 12:30 AM");
    expect(hint()).toContain("They do not continue by themselves");
  });

  it("has nothing to choose while automatic updates are off", async () => {
    await openWith(check([updatedHere]), { ...DEFAULT_HOST_SETTINGS, automaticServerUpdates: false, automaticRuntimeUpdates: false });
    expect(document.querySelector("[data-fleet-auto-window]")?.hasAttribute("data-disabled")).toBe(true);
  });

  it("on the desktop app, turning the app & server switch off also pauses the app's own installs", async () => {
    const setInstallPolicy = vi.fn(async (policy: string) => ({ ...desktopState, installPolicy: policy }));
    const desktopState = { enabled: true, status: "idle", channel: "nightly", installPolicy: "restart-when-idle" };
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { getUpdateState: async () => desktopState, setInstallPolicy },
    });
    cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
    const transport = await openWith(check([updatedHere]));
    await act(async () => { await Promise.resolve(); });

    const serverSwitch = document.querySelector<HTMLElement>("[data-fleet-auto-servers]");
    expect(document.querySelector("[data-fleet-auto-update-settings]")?.textContent).toContain("GOAT 2 app & server");
    expect(serverSwitch?.getAttribute("aria-checked")).toBe("true");
    act(() => { serverSwitch?.click(); });

    expect(transport.last("update_settings")?.["automaticServerUpdates"]).toBe(false);
    expect(setInstallPolicy).toHaveBeenCalledWith("paused");
  });

  it("pauses the desktop app's installs whenever the host switch is off, with no dialog open", async () => {
    const desktopState = { enabled: true, status: "idle", channel: "nightly", installPolicy: "restart-when-idle" };
    const setInstallPolicy = vi.fn(async (policy: string) => ({ ...desktopState, installPolicy: policy }));
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { getUpdateState: async () => desktopState, setInstallPolicy },
    });
    cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
    const transport = new ScriptedTransport();
    let entries: OutboxEntry[] = [];
    const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
    const client = new HostClient(transport, { outbox, cache: null, demo: null });
    transport.setState("open");
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
          <AutoUpdateDesktopSync />
        </HostProvider>,
      );
    });
    await act(async () => { await Promise.resolve(); });
    // Turned off from somewhere else (goat2 settings, another client).
    act(() => { transport.replySettings({ ...DEFAULT_HOST_SETTINGS, automaticServerUpdates: false }); });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    expect(setInstallPolicy).toHaveBeenCalledWith("paused");
  });
});
