// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio exercises UpdateButton.tsx and ProviderUpdatesTrigger.tsx across stem boundaries
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandError, CommandValue } from "@goat2/contracts-rs";
import clientFrameSchema from "@goat2/contracts-rs/schema/ClientFrame.schema.json";
import { HostClient } from "../host/client.ts";
import { fleetUpdateProbe } from "../host/fleetUpdateProbe.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
  SshHostPrepareResult,
} from "../host/fleetUpdateRpc.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProviderUpdatesAction } from "../components/ProviderUpdatesAction.tsx";
import { ProviderUpdatesTriggerCore } from "./ProviderUpdatesTrigger.tsx";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog, type UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(() => ProviderUpdatesTriggerCore.preload());
type RawClientFrame = Readonly<Record<string, unknown>>;
class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: RawClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as RawClientFrame); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
  framesOf(type: string): RawClientFrame[] { return this.sent.filter((f) => f["type"] === type); }
  reqIdAt(type: string, index: number): string {
    const reqId = this.framesOf(type)[index]?.["reqId"];
    if (typeof reqId !== "string") throw new Error(`Missing "${type}" frame[${index}] reqId`);
    return reqId;
  }
  lastReqId(type: string): string {
    const reqId = this.framesOf(type).at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error(`Missing "${type}" frame reqId`);
    return reqId;
  }
  replyOk(reqId: string, value: unknown) {
    this.emit({ type: "command_result", reqId, ok: true, value: value as unknown as CommandValue });
  }
  replyError(reqId: string, error: CommandError) {
    this.emit({ type: "command_result", reqId, ok: false, error });
  }
}
const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
};
function installDomShims(): () => void {
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  class NoopResizeObserver implements ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: NoopResizeObserver });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: false, media: "", onchange: null,
      addEventListener: vi.fn(), removeEventListener: vi.fn(),
      addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(),
    }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  return () => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  };
}
const cleanups: Array<() => void> = [];
async function flushMicrotasks(): Promise<void> {
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}
function resetMountedRoots() {
  while (cleanups.length > 1) cleanups.pop()?.();
  document.body.innerHTML = "";
}
function mountWithHost(element: ReactElement, options: { readonly open?: boolean } = {}) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  if (options.open !== false) {
    transport.open();
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          {element}
        </HostProvider>
      </V1I18n>,
    );
  });
  return { transport, client, container };
}
const makeApp = (over: Partial<FleetAppOrServerUpdateItem> = {}): FleetAppOrServerUpdateItem => ({
  id: "app:local", kind: "app", hostId: "local", hostName: "MacBook Pro", transport: "local",
  currentVersion: "0.24.0", targetVersion: "0.25.0", status: "update_available",
  needsPrepare: false, error: null, isHome: true, ...over,
});
const makeServer = (over: Partial<FleetAppOrServerUpdateItem> = {}): FleetAppOrServerUpdateItem => ({
  id: "server:studio-mac", kind: "server", hostId: "studio-mac", hostName: "studio-mac", transport: "pen",
  currentVersion: "0.24.0", targetVersion: "0.25.0", status: "update_available",
  needsPrepare: false, error: null, isHome: false, ...over,
});
const makePrepare = (over: Partial<FleetAppOrServerUpdateItem> = {}): FleetAppOrServerUpdateItem => ({
  id: "server:cc-07", kind: "server", hostId: "cc-07", hostName: "cc-07", hostSubtitle: "Cursor Cloud",
  transport: "ssh", sshHost: "cc-07", currentVersion: null, targetVersion: "0.25.0",
  status: "needs_prepare", needsPrepare: true, error: null, isHome: false, ...over,
});
const makeRuntime = (over: Omit<Partial<FleetRuntimeUpdateItem>, "hostSubtitle"> & { hostSubtitle?: string | undefined } = {}): FleetRuntimeUpdateItem => ({
  id: "runtime:cc-04:codex", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud",
  isHome: false, runtime: "codex", runtimeLabel: "Codex", currentVersion: "0.42.0",
  targetVersion: "0.43.1", updateCommand: "npm install -g @openai/codex@latest",
  status: "update_available", error: null, ...over,
} as FleetRuntimeUpdateItem);
const makeCheck = (over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult => ({
  checkedAt: "2026-12-02T12:00:00.000Z", checkingMore: false, appAndServers: [], runtimes: [], ...over,
});
function makeFullSnapshot(over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult {
  return makeCheck({
    appAndServers: [makeApp(), makeServer(), makePrepare()],
    runtimes: [
      // Intentionally place Child before Home to verify display + apply sorting
      makeRuntime({
        id: "runtime:cc-04:opencodex", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud",
        isHome: false, runtime: "opencodex", runtimeLabel: "OpenCodex",
        currentVersion: "0.11.0", targetVersion: "0.12.0",
      }),
      makeRuntime({
        id: "runtime:local:opencodex", hostId: "local", hostName: "MacBook Pro", hostSubtitle: undefined,
        isHome: true, runtime: "opencodex", runtimeLabel: "OpenCodex",
        currentVersion: "0.11.0", targetVersion: "0.12.0",
      }),
      makeRuntime(),
    ],
    ...over,
  });
}
function getDialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>("[data-fleet-update-dialog]");
  if (!el) throw new Error("Expected [data-fleet-update-dialog] in document.body");
  return el;
}
function getTab(tab: "app_and_servers" | "runtimes"): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>(`[data-fleet-tab="${tab}"]`);
  if (!el) throw new Error(`Expected tab "${tab}"`);
  return el;
}
function getRowCheckbox(rowId: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-fleet-row="${rowId}"] [data-slot="checkbox"]`);
  if (!el) throw new Error(`Expected checkbox in row "${rowId}"`);
  return el;
}
function pressKey(target: HTMLElement, key: string) {
  act(() => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
}
async function mountOpenDialog(
  snapshot: FleetUpdateCheckResult,
  props: Partial<UpdateEverythingDialogProps> = {},
) {
  const onOpenChange = props.onOpenChange ?? vi.fn();
  const mounted = mountWithHost(
    <UpdateEverythingDialog open={true} onOpenChange={onOpenChange} {...props} />,
  );
  act(() => {
    mounted.transport.replyOk(mounted.transport.lastReqId("fleet_update_check"), snapshot);
  });
  await flushMicrotasks();
  return { ...mounted, onOpenChange };
}
beforeEach(() => {
  setWebLocaleForTest("en");
  cleanups.push(installDomShims());
});
afterEach(() => {
  vi.useRealTimers();
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});
describe("desktop update rail", () => {
  it("gives the rail button the size of its neighbours", async () => {
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: {
      getUpdateState: vi.fn().mockResolvedValue(null), onUpdateState: vi.fn(() => () => {}), checkForUpdate: vi.fn(),
    } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
      expect(trigger?.style.width).toBe("30px");
      expect(trigger?.style.height).toBe("30px");
    } finally { delete window.goat2Desktop; }
  });
  it("offers install and restart for a downloaded app update", async () => {
    const state = { enabled: true, status: "downloaded", currentVersion: "1.0.0", availableVersion: "1.1.0", downloadedVersion: "1.1.0", installPolicy: "restart-when-idle", pendingRestartReason: null, errorContext: null, message: null };
    const installUpdate = vi.fn().mockResolvedValue({ state });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: vi.fn().mockResolvedValue(state), onUpdateState: vi.fn(() => () => {}), checkForUpdate: vi.fn(), installUpdate } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      await act(async () => { container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]')?.click(); });
      const button = document.querySelector<HTMLButtonElement>("[data-update-ready-restart]");
      expect(button?.textContent).toBe("Restart now");
      await act(async () => { button?.click(); });
      expect(installUpdate).not.toHaveBeenCalled();
    } finally { delete window.goat2Desktop; }
  });
  it("asks before restarting a staged update even when the host is offline", async () => {
    const state = { enabled: true, status: "ready", preStaged: true, currentVersion: "1.0.0", stagedVersion: "1.2.0", pendingRestartReason: null, errorContext: null };
    const installUpdate = vi.fn().mockResolvedValue({ state });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: async () => state, onUpdateState: () => () => {}, checkForUpdate: vi.fn(), installUpdate } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />, { open: false });
      await flushMicrotasks();
      const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
      expect(trigger?.getAttribute("aria-label")).toBe("Restart to update");
      await act(async () => { trigger?.click(); });
      expect(installUpdate).not.toHaveBeenCalled();
      expect(document.querySelector("[data-update-ready-restart]")?.textContent).toBe("Restart now");
      expect(document.querySelector('[data-fleet-row="local:desktop"]')).toBeNull();
    } finally { delete window.goat2Desktop; }
  });
  it("names a stale host core on the rail, counts it and opens the dialog instead of restarting the app", async () => {
    const hostCore = { runningVersion: "v0.9.0", shippedVersion: "v1.0.0", replaceQueued: true, busyThreads: 2 };
    for (const status of ["up-to-date", "ready"]) {
      const state = { enabled: true, status, preStaged: true, currentVersion: "1.0.0", stagedVersion: status === "ready" ? "1.1.0" : null, pendingRestartReason: null, errorContext: null, hostCore };
      const installUpdate = vi.fn().mockResolvedValue({ state });
      Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: async () => state, onUpdateState: () => () => {}, checkForUpdate: vi.fn().mockResolvedValue({ checked: true, state }), installUpdate } });
      try {
        const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
        await flushMicrotasks();
        const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
        expect(trigger?.getAttribute("aria-label")).toBe("Host core restart required");
        expect(trigger?.textContent).toBe(status === "ready" ? "2" : "1");
        await act(async () => { trigger?.click(); });
        expect(installUpdate).not.toHaveBeenCalled();
        expect(document.querySelector("[data-host-core-notice]")?.textContent).toContain("v0.9.0 → v1.0.0");
      } finally { delete window.goat2Desktop; while (cleanups.length > 0) cleanups.pop()?.(); document.body.innerHTML = ""; }
    }
  });
  it("shows the desktop update in the dialog and downloads it", async () => {
    const state = { enabled: true, status: "available", currentVersion: "1.0.0", availableVersion: "1.1.0", downloadedVersion: null, downloadPercent: null, message: null };
    const downloadUpdate = vi.fn().mockResolvedValue({ state });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: vi.fn().mockResolvedValue(state), onUpdateState: vi.fn(() => () => {}), checkForUpdate: vi.fn(), downloadUpdate } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      expect(container.querySelector('[data-fleet-update-trigger="sidebar"]')?.textContent).toBe("1");
      await act(async () => { container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]')?.click(); });
      expect(document.body.textContent).toContain("1.0.0");
      expect(document.body.textContent).toContain("1.1.0");
      const button = [...document.querySelectorAll("button")].find((el) => el.textContent === "Download");
      expect(button).toBeDefined();
      await act(async () => { button?.click(); });
      expect(downloadUpdate).toHaveBeenCalledOnce();
    } finally { delete window.goat2Desktop; }
  });
  it("checks once when the local feed reports a newer nightly", async () => {
    const state = { enabled: true, status: "up-to-date", currentVersion: "0.1.0-nightly.20261204.8" };
    const checkForUpdate = vi.fn().mockResolvedValue({ checked: true, state });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: vi.fn().mockResolvedValue(state), onUpdateState: vi.fn(() => () => {}), checkForUpdate } });
    try {
      const { transport } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      const older = makeCheck({ appAndServers: [makeServer({ currentVersion: "0.1.0-nightly.20261204.7", isHome: true, targetVersion: "v0.1.0-nightly.20261204.8" })] });
      act(() => { transport.replyOk(transport.lastReqId("fleet_update_check"), older); });
      await flushMicrotasks();
      expect(checkForUpdate).not.toHaveBeenCalled();
      act(() => { transport.close(); transport.open(); });
      const snapshot = makeCheck({ appAndServers: [makeServer({ isHome: true, transport: "local", currentVersion: state.currentVersion, targetVersion: "goat2-v0.1.0-nightly.20261205.1" })] });
      act(() => { transport.replyOk(transport.lastReqId("fleet_update_check"), snapshot); });
      await flushMicrotasks();
      expect(checkForUpdate).toHaveBeenCalledTimes(1);
      act(() => { transport.close(); transport.open(); transport.replyOk(transport.lastReqId("fleet_update_check"), snapshot); });
      await flushMicrotasks();
      expect(checkForUpdate).toHaveBeenCalledTimes(1);
    } finally { delete window.goat2Desktop; }
  });
  it("checks the desktop updater when opening the idle rail control", async () => {
    const state = { enabled: true, status: "up-to-date", currentVersion: "1.0.0" };
    const checkForUpdate = vi.fn().mockResolvedValue({ checked: true, state });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getUpdateState: vi.fn().mockResolvedValue(state), onUpdateState: vi.fn(() => () => {}), checkForUpdate } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      await act(async () => { container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]')?.click(); });
      expect(checkForUpdate).toHaveBeenCalledOnce();
      expect(document.querySelector('[data-fleet-update-dialog]')).not.toBeNull();
      const app = document.querySelector('[data-fleet-row="local:desktop"]');
      expect(app?.textContent).toContain("Up to date");
      expect(app?.querySelector("button")).toBeNull();
    } finally { delete window.goat2Desktop; }
  });
  it("offers a guarded restart only for an explicit, current ready menu result", async () => {
    const state = { enabled: true, status: "available", currentVersion: "1.0.0", availableVersion: "1.1.0", epoch: "app", seq: 1 };
    vi.useFakeTimers({ toFake: ["Date", "requestAnimationFrame", "cancelAnimationFrame"] });
    const checkForUpdate = vi.fn(), installUpdate = vi.fn(), acknowledge = vi.fn(async (_stage: string) => true);
    const downloadUpdate = vi.fn(async () => ({ completed: false, state: { message: "Read only" } }));
    let menu: ((result: import("../env.d.ts").UpdateMenuResult) => void) | undefined;
    let push!: (state: object) => void;
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: {
      getUpdateState: async () => state, onUpdateState: (f: typeof push) => { push = f; return () => {}; },
      checkForUpdate, installUpdate, downloadUpdate, onUpdateMenu: (f: typeof menu) => { menu = f; return () => { menu = undefined; }; },
    } });
    try {
      const { container } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      await flushMicrotasks();
      const result = () => document.querySelector("[data-update-menu-popover]");
      const message = { deadline: Date.now() + 2000, title: "Check failed", message: "Latest check failed", detail: "Network unavailable", warning: true, acknowledge };
      await act(async () => menu?.({ ...message, title: "Update available", message: "Version 1.1.0", warning: false, detail: "Running 1.0.0", download: { epoch: "app", seq: 1 } }));
      result()!.querySelector("h2")!.checkVisibility = () => true;
      await act(async () => [...document.querySelectorAll("button")].find(b => b.textContent === "Download")?.click());
      expect(downloadUpdate).toHaveBeenCalledOnce();
      expect(acknowledge.mock.calls).toEqual([["claim"], ["shown"]]);
      expect(result()?.textContent).toContain("Read only");
      acknowledge.mockClear();
      await act(async () => menu?.(message));
      expect(result()?.textContent).toContain("Network unavailable");
      const title = result()!.querySelector("h2")!;
      const frame = () => act(() => { vi.advanceTimersToNextFrame(); });
      for (const visible of [false, true]) {
        title.checkVisibility = options => visible && !!options?.opacityProperty;
        frame();
        expect(acknowledge.mock.calls).toEqual([["claim"]]);
      }
      frame();
      expect(acknowledge.mock.calls).toEqual([["claim"], ["shown"]]);
      let seq = 1;
      for (const patch of [{}, { installPolicy: "paused" }, { pendingRestartReason: "running-work" },
        { hostCore: { busyThreads: 2 } }, { errorContext: "install", message: "failed" }]) {
        act(() => push({ ...state, status: "ready", stagedVersion: "1.1.0", seq: ++seq, ...patch }));
        expect(result()?.textContent).toContain("Latest check failed");
        expect(document.querySelector("[data-update-ready-restart], [data-fleet-update-dialog]")).toBeNull();
      }
      await act(async () => result()?.querySelector("button")?.click());
      frame();
      expect(document.activeElement).toBe(container.querySelector("[data-fleet-update-trigger]"));
      act(() => push({ ...state, status: "ready", seq: ++seq, stagedVersion: "1.1.0" }));
      expect(document.querySelector("[data-update-ready-popover]")).toBeNull();
      await act(async () => menu?.({ ...message, acknowledge: async () => false }));
      expect(result()).toBeNull();
      expect(checkForUpdate).not.toHaveBeenCalled();
      const restart = () => document.querySelector<HTMLButtonElement>("[data-update-ready-restart]");
      const ready = { epoch: "app", seq, version: "1.1.0" };
      const offer = { ...message, title: "Update ready", warning: false };
      await act(async () => menu?.({ ...offer, ready: { ...ready, version: "old" } }));
      expect(restart()).toBeNull();
      await act(async () => menu?.({ ...offer, ready }));
      expect(restart()?.textContent).toBe("Restart now");
      expect(document.querySelector("[data-update-ready-popover]")?.textContent).toContain("Later");
      act(() => { vi.advanceTimersByTime(600); restart()?.click(); });
      expect(installUpdate).not.toHaveBeenCalled();
      const show = async () => {
        document.querySelector<HTMLElement>("[data-update-ready-popover] h2")!.checkVisibility = () => true;
        frame(); frame();
        await flushMicrotasks();
      };
      await show();
      act(() => { vi.advanceTimersByTime(499); restart()?.click(); });
      expect(installUpdate).not.toHaveBeenCalled();
      act(() => push({ ...state, status: "ready", seq: ++seq, stagedVersion: "1.1.0" }));
      expect(restart()).toBeNull();
      const expectedReady = { ...ready, seq };
      await act(async () => menu?.({ ...offer, ready: expectedReady }));
      await show();
      installUpdate.mockResolvedValue({ accepted: false, state: { message: "Stopped" } });
      await act(async () => { vi.advanceTimersByTime(500); restart()?.click(); });
      expect(installUpdate).toHaveBeenCalledExactlyOnceWith({ expectedReady });
      expect(result()?.textContent).toContain("Stopped");
      act(() => push({ ...state, seq: ++seq, status: "up-to-date" }));
    } finally { delete window.goat2Desktop; }
  });
  it("keeps the desktop rail update control visible when the fleet count falls to zero", async () => {
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: {
      getUpdateState: vi.fn().mockResolvedValue(null), onUpdateState: vi.fn(() => () => {}), checkForUpdate: vi.fn(),
    } });
    try {
      const { transport, container, client } = mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
      const trigger = () => container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
      expect(trigger()?.getAttribute("aria-label")).toBe("Check updates");
      act(() => { transport.replyOk(transport.lastReqId("fleet_update_check"), makeCheck({ appAndServers: [makeApp(), makeServer()] })); });
      await flushMicrotasks();
      expect(trigger()?.textContent).toBe("2");
      act(() => fleetUpdateProbe(client).setDisplayedCount(123));
      expect(trigger()?.textContent).toBe("99+");
      expect(trigger()?.getAttribute("aria-label")).toBe("Updates available: 123");
      act(() => { transport.close(); transport.open(); });
      act(() => { transport.replyOk(transport.lastReqId("fleet_update_check"), makeCheck()); });
      await flushMicrotasks();
      expect(trigger()?.getAttribute("aria-label")).toBe("Check updates");
      expect(trigger()?.textContent).toBe("");
    } finally {
      delete window.goat2Desktop;
    }
  });
});
