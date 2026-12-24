// @vitest-environment jsdom
// A goat2-host older than the installed app is never hidden: the Update dialog names both versions, what the
// replacement waits for, and restarts the host on request, asking first while work runs.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import type { DesktopHostCoreState, DesktopUpdateState, RestartHostResult } from "../env.d.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "../generalSettingsHost.ts";
import { V1I18n } from "../i18n.tsx";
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

const INSTALLED = "0.1.0-nightly.20261205.1";
const NEXT = "0.1.0-nightly.20261206.1";
// The rows exactly as goat2-host sends them (fleet_updater.rs probe_server: the desktop app is never selectable).
const appRow = (host: string, label: string) => ({
  id: host + ":desktop", host, machineLabel: label, kind: "desktop_app", currentVersion: INSTALLED,
  availableVersion: null, updateAvailable: false, selectable: false, reason: "managed by desktop app updater",
});
const serverRow = (host: string, label: string) => ({
  id: host + ":server", host, machineLabel: label, kind: "host_server", currentVersion: INSTALLED,
  availableVersion: INSTALLED, updateAvailable: false, selectable: false, reason: "up_to_date",
});
const fleet = (appAndServers: unknown[]) => ({
  checkedAt: "2026-12-05T12:00:00.000Z", checkingMore: false, appAndServers, runtimes: [], autoUpdate: [],
});
const MAC = [appRow("local", "MacBook Pro"), serverRow("local", "MacBook Pro"), serverRow("studio", "mac-studio")];

function desktopState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle", pendingUpdate: null, recoveryStatus: null, hostArch: "arm64", appArch: "arm64",
    runningUnderArm64Translation: false, enabled: true, status: "up-to-date", channel: "nightly", currentVersion: INSTALLED,
    availableVersion: null, downloadedVersion: null, releaseNotes: [], omittedReleaseCount: 0, downloadPercent: null,
    checkedAt: "2026-12-05T11:59:00.000Z", message: null, errorContext: null, canRetry: false, pendingRestartReason: null,
    ...over,
  };
}

function installBridge(initial: DesktopUpdateState) {
  let push: ((next: DesktopUpdateState) => void) | null = null;
  const result = (state: DesktopUpdateState) => ({ accepted: true, completed: false, state });
  const bridge = {
    getUpdateState: vi.fn(async () => initial),
    onUpdateState: vi.fn((listener: (next: DesktopUpdateState) => void) => { push = listener; return () => { push = null; }; }),
    checkForUpdate: vi.fn(async () => ({ checked: true, state: initial })),
    downloadUpdate: vi.fn(async () => result(initial)),
    installUpdate: vi.fn(async () => result(initial)),
    restartHostCore: vi.fn(async (_force: boolean): Promise<RestartHostResult> => ({ kind: "replaced" })),
    setInstallPolicy: vi.fn(async (installPolicy: DesktopUpdateState["installPolicy"]) => ({ ...initial, installPolicy })),
  };
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: bridge });
  cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
  return { bridge, push: (next: DesktopUpdateState) => act(() => { push?.(next); }) };
}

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

const settle = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });

async function openWith(value: unknown, settings: unknown = DEFAULT_HOST_SETTINGS) {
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
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(value); });
  await settle();
  act(() => { transport.replySettings(settings); });
  await settle();
  return transport;
}


const STALE: DesktopHostCoreState = {
  runningVersion: "v0.1.0-nightly.20261204.1", shippedVersion: "v" + INSTALLED, replaceQueued: true, busyThreads: 2,
};
const query = (selector: string) => document.querySelector<HTMLElement>(selector);
const text = (selector: string) => query(selector)?.textContent ?? null;
const click = async (selector: string) => {
  const el = query(selector);
  if (!el) throw new Error("expected " + selector);
  await act(async () => { el.click(); });
  await settle();
};

describe("the stale host core notice", () => {
  it("names both versions, the runs it waits for and the restart", async () => {
    installBridge(desktopState({ hostCore: STALE }));
    await openWith(fleet(MAC));
    expect(text("[data-host-core-notice] h3")).toBe("Host core restart required");
    expect(text("[data-host-core-versions]")).toBe("Host core: v0.1.0-nightly.20261204.1 → v" + INSTALLED);
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once 2 running tasks finish.");
    expect(text("[data-host-core-restart]")).toBe("Restart host now");
    expect(query('[data-fleet-tab="app_and_servers"]')?.getAttribute("aria-selected")).toBe("true");
  });

  it("follows the count and the queue, and goes once the host caught up", async () => {
    const { push } = installBridge(desktopState({ hostCore: STALE }));
    await openWith(fleet(MAC));
    push(desktopState({ hostCore: { ...STALE, busyThreads: 1 } }));
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once 1 running task finishes.");
    push(desktopState({ hostCore: { ...STALE, busyThreads: null } }));
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once no work is running.");
    push(desktopState({ hostCore: { ...STALE, replaceQueued: false } }));
    expect(text("[data-host-core-waits]")).toContain("does not restart by itself");
    push(desktopState({ hostCore: null }));
    expect(query("[data-host-core-notice]")).toBeNull();
  });

  it("asks before it stops running work, and only the confirmed answer forces", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: STALE }));
    await openWith(fleet(MAC));
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    expect(query("[data-host-core-confirm]")?.textContent).toContain("2 running tasks will stop");
    await click("[data-host-core-confirm-cancel]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    await click("[data-host-core-restart]");
    await click("[data-host-core-confirm-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[true]]);
  });

  it("restarts an idle host at once, and asks when work began meanwhile", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: 0 } }));
    bridge.restartHostCore.mockResolvedValueOnce({ kind: "busy", busyThreads: 1 });
    await openWith(fleet(MAC));
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[false]]);
    expect(query("[data-host-core-confirm]")?.textContent).toContain("1 running task will stop");
    await click("[data-host-core-confirm-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[false], [true]]);
  });

  it("asks when the running work is unknown", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: null } }));
    await openWith(fleet(MAC));
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    expect(query("[data-host-core-confirm]")?.textContent).toContain("Work may still be running");
  });

  it("says why a host could not be restarted, and offers it again", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: 0 } }));
    bridge.restartHostCore.mockResolvedValueOnce({ kind: "refused", reason: "another GOAT 2 app started it." });
    await openWith(fleet(MAC));
    await click("[data-host-core-restart]");
    expect(text("[data-host-core-refused]")).toBe("The host core was not restarted: another GOAT 2 app started it.");
    expect(query("[data-host-core-restart]")?.hasAttribute("disabled")).toBe(false);
  });

  it("shows nothing while app and host match", async () => {
    installBridge(desktopState());
    await openWith(fleet(MAC));
    expect(query("[data-host-core-notice]")).toBeNull();
  });
});
