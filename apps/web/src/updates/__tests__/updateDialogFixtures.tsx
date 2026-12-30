import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { vi } from "vitest";
import type { DesktopUpdateState } from "../../env.d.ts";
import { DEFAULT_HOST_SETTINGS } from "../../generalSettingsHost.ts";
import { HostClient } from "../../host/client.ts";
import type { FleetAppOrServerUpdateItem, FleetUpdateCheckResult } from "../../host/fleetUpdateRpc.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { ClientFrame, CommandError, CommandValue, HostFrame, HostSettings } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { V1I18n } from "../../i18n.tsx";
import { UpdateEverythingDialog } from "../UpdateEverythingDialog.tsx";
import type { FleetUpdateTab } from "../updateEverything.logic.ts";

type RawFrame = Readonly<Record<string, unknown>>;

export class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  private sent: RawFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();

  send(f: ClientFrame) { this.sent.push(f as unknown as RawFrame); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  private setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  private emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
  framesOf(type: string) { return this.sent.filter((f) => f["type"] === type); }
  last(type: string) { return this.framesOf(type).at(-1); }
  checks() { return this.framesOf("fleet_update_check"); }

  private lastReqId(type: string) {
    const reqId = this.last(type)?.["reqId"];
    if (typeof reqId !== "string") throw new Error(`Missing "${type}" frame reqId`);
    return reqId;
  }
  reply(type: string, value: unknown) {
    this.emit({ type: "command_result", reqId: this.lastReqId(type), ok: true, value: value as CommandValue });
  }
  replyAndFlush(type: string, value: unknown, count = 2) {
    act(() => { this.reply(type, value); });
    return flushMicrotasks(count);
  }
  failAndFlush(type: string, error: CommandError) {
    act(() => {
      this.emit({ type: "command_result", reqId: this.lastReqId(type), ok: false, error });
    });
    return flushMicrotasks(2);
  }
  replySettings(settings: unknown) {
    const subId = this.last("subscribe_settings")?.["subId"];
    if (typeof subId !== "string") throw new Error("expected a subscribe_settings frame");
    this.emit({ type: "settings", subId, settings: settings as HostSettings });
  }
}

function installDomShims(legacyMedia: boolean) {
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class { observe() {} unobserve() {} disconnect() {} },
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn(),
      ...(legacyMedia && { media: "", onchange: null, addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn() }),
    }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  };
}

export const settle = (count = 3) => act(async () => {
  for (let i = 0; i < count; i++) await Promise.resolve();
});

export async function flushMicrotasks(count = 3) {
  await settle(count);
}

interface HostOptions {
  transport?: ScriptedTransport;
  open?: boolean;
  desktop?: boolean;
  configure?: (client: HostClient) => void;
}

export type DialogFixture = ReturnType<typeof setupDialog>;

export function setupDialog({ legacyMedia = false, localeOnOpen = false, resetLocale = true } = {}) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (!localeOnOpen) setWebLocaleForTest("en");
  const restoreShims = installDomShims(legacyMedia);
  const cleanups: Array<() => void> = [];
  function unmountAll() {
    while (cleanups.length > 0) cleanups.pop()?.();
  }
  function resetMountedRoots() {
    unmountAll();
    document.body.innerHTML = "";
  }
  function cleanup() {
    unmountAll();
    restoreShims();
    document.body.innerHTML = "";
    if (resetLocale) setWebLocaleForTest(null);
    vi.restoreAllMocks();
  }

  function createHost({ transport = new ScriptedTransport(), open = true, desktop = false, configure }: HostOptions = {}) {
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    cleanups.push(() => client.close());
    configure?.(client);
    if (open) transport.open();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => { act(() => root.unmount()); container.remove(); });
    function render(element: ReactElement) {
      const host = (
        <HostProvider value={{ client, now: () => new Date(), desktop, build: null }}>
          {element}
        </HostProvider>
      );
      act(() => root.render(desktop ? host : <V1I18n>{host}</V1I18n>));
    }
    return { transport, client, container, render };
  }

  function mountWithHost(element: ReactElement, options?: HostOptions) {
    const host = createHost(options);
    host.render(element);
    return host;
  }

  async function openWith(check: unknown, initialTab?: FleetUpdateTab) {
    const { transport } = mountWithHost(
      <UpdateEverythingDialog open onOpenChange={() => {}} {...(initialTab && { initialTab })} />,
    );
    act(() => { transport.reply("fleet_update_check", check); });
    await settle(2);
    return transport;
  }

  async function openDesktop(value: unknown, settings: unknown = DEFAULT_HOST_SETTINGS) {
    const { transport } = mountWithHost(<UpdateEverythingDialog open onOpenChange={() => {}} />);
    act(() => { transport.reply("fleet_update_check", value); });
    await settle();
    act(() => { transport.replySettings(settings); });
    await settle();
    return transport;
  }

  function installDesktop(bridge: object) {
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: bridge });
    cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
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
      setInstallPolicy: vi.fn(async (installPolicy: DesktopUpdateState["installPolicy"]) => ({ ...initial, installPolicy })),
    };
    installDesktop(bridge);
    return { bridge, push: (next: DesktopUpdateState) => act(() => { push?.(next); }) };
  }

  return { cleanup, resetMountedRoots, createHost, mountWithHost, openWith, openDesktop, installDesktop, installBridge };
}

export const INSTALLED = "0.1.0-nightly.20261205.1";
export const NEXT = "0.1.0-nightly.20261206.1";
// The rows exactly as goat2-host sends them (fleet_updater.rs probe_server: the desktop app is never selectable).
export const appRow = (host: string, label: string) => ({
  id: host + ":desktop", host, machineLabel: label, kind: "desktop_app", currentVersion: INSTALLED,
  availableVersion: null, updateAvailable: false, selectable: false, reason: "managed by desktop app updater",
});
export const serverRow = (host: string, label: string) => ({
  id: host + ":server", host, machineLabel: label, kind: "host_server", currentVersion: INSTALLED,
  availableVersion: INSTALLED, updateAvailable: false, selectable: false, reason: "up_to_date",
});
export const fleet = (appAndServers: unknown[] = macRows()) => ({
  checkedAt: "2026-12-05T12:00:00.000Z", checkingMore: false, appAndServers, runtimes: [], autoUpdate: [],
});
export const macRows = () => [appRow("local", "MacBook Pro"), serverRow("local", "MacBook Pro"), serverRow("studio", "mac-studio")];

export function desktopState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle", pendingUpdate: null, recoveryStatus: null, hostArch: "arm64", appArch: "arm64",
    runningUnderArm64Translation: false, enabled: true, status: "up-to-date", channel: "nightly", currentVersion: INSTALLED,
    availableVersion: null, downloadedVersion: null, releaseNotes: [], omittedReleaseCount: 0, downloadPercent: null,
    checkedAt: "2026-12-05T11:59:00.000Z", message: null, errorContext: null, canRetry: false, pendingRestartReason: null,
    ...over,
  };
}

export const makeApp = (over: Partial<FleetAppOrServerUpdateItem> = {}): FleetAppOrServerUpdateItem => ({
  id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro", transport: "local",
  currentVersion: "0.24.0", targetVersion: "0.25.0", status: "update_available",
  needsPrepare: false, error: null, isHome: true, ...over,
});

export const makeCheck = (over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult => ({
  checkedAt: "2026-12-02T12:00:00.000Z", checkingMore: false, appAndServers: [], runtimes: [], ...over,
});

// Rows exactly as goat2-host serializes FleetRuntimeUpdateEntry.
export const hostRuntime = (runtime: string, over: Record<string, unknown>) => ({
  id: "dev-studio:" + runtime, host: "pen-macstudio", machineLabel: "macstudio", runtime,
  kind: "provider_cli", openCodexRole: null, currentVersion: "1.0.0", ...over,
});
const unknownLatest = { updateAvailable: false, selectable: false, reason: "latest_version_unknown" } as const;
export const studioCheck = () => ({
  checkedAt: "2026-12-03T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [
    hostRuntime("claude", unknownLatest),
    hostRuntime("cursor", unknownLatest),
    hostRuntime("codex", { availableVersion: "1.1.0", updateAvailable: true, selectable: true }),
  ],
});

// Rows exactly as goat2-host serializes FleetRuntimeUpdateEntry / FleetServerUpdateEntry.
export const runtime = (target: string, host: string, label: string, name: string, over: Record<string, unknown> = {}) => ({
  id: target + ":" + name, host, machineLabel: label, runtime: name,
  kind: name === "opencodex" ? "opencodex" : "provider_cli", openCodexRole: null,
  currentVersion: "1.0.0", availableVersion: "1.1.0", updateAvailable: true, selectable: true, ...over,
});
export const upToDate = () => ({ availableVersion: "1.0.0", updateAvailable: false, selectable: false, reason: "up_to_date" });

export const el = (selector: string) => {
  const found = document.querySelector<HTMLElement>(selector);
  if (!found) throw new Error("expected " + selector);
  return found;
};

export function row(id: string): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-fleet-row="' + id + '"]');
  if (!el) throw new Error("expected row " + id);
  return el;
}

export const machine = (host: string) => el('[data-fleet-machine="' + host + '"]');
export const applyLabel = () => document.querySelector("[data-fleet-update-apply]")?.textContent;

export function getTab(tab: "app_and_servers" | "runtimes"): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>(`[data-fleet-tab="${tab}"]`);
  if (!el) throw new Error(`Expected tab "${tab}"`);
  return el;
}
export function getRowCheckbox(rowId: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-fleet-row="${rowId}"] [data-slot="checkbox"]`);
  if (!el) throw new Error(`Expected checkbox in row "${rowId}"`);
  return el;
}
