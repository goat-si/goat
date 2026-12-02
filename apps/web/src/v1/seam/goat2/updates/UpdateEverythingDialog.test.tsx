// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandError, CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
  SshHostPrepareResult,
} from "../../../../host/fleetUpdateRpc.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { ProviderUpdatesAction } from "../../components/ProviderUpdatesAction.tsx";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog, type UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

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
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function mountWithHost(element: ReactElement) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();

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

const makeRuntime = (over: Partial<FleetRuntimeUpdateItem> = {}): FleetRuntimeUpdateItem => ({
  id: "runtime:cc-04:codex", hostId: "cc-04", hostName: "cc-04", hostSubtitle: "Cursor Cloud",
  isHome: false, runtime: "codex", runtimeLabel: "Codex", currentVersion: "0.42.0",
  targetVersion: "0.43.1", updateCommand: "npm install -g @openai/codex@latest",
  status: "update_available", error: null, ...over,
});

function makeFullSnapshot(over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult {
  return {
    checkedAt: "2026-12-02T12:00:00.000Z",
    checkingMore: false,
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
  };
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

describe("UpdateEverythingDialog", () => {
  it("renders Update header, 2-tab segmented control with live counts, and switches tabs by click and keyboard", async () => {
    await mountOpenDialog(makeFullSnapshot());
    const dialog = getDialog();
    expect(dialog.querySelector('[data-slot="dialog-title"]')?.textContent).toBe("Update");

    const appTab = getTab("app_and_servers");
    const runtimesTab = getTab("runtimes");
    expect(appTab.textContent).toContain("App & servers");
    expect(appTab.querySelector("[data-fleet-tab-count]")?.textContent).toBe("3");
    expect(runtimesTab.textContent).toContain("Runtimes");
    expect(runtimesTab.querySelector("[data-fleet-tab-count]")?.textContent).toBe("3");
    expect(appTab.getAttribute("aria-selected")).toBe("true");
    expect(dialog.querySelector('[data-fleet-panel="app_and_servers"]')).not.toBeNull();

    // Click switch
    act(() => { runtimesTab.click(); });
    expect(runtimesTab.getAttribute("aria-selected")).toBe("true");
    expect(appTab.getAttribute("aria-selected")).toBe("false");
    expect(dialog.querySelector('[data-fleet-panel="runtimes"]')).not.toBeNull();

    // Keyboard: ArrowLeft, ArrowRight, Home, End
    act(() => { runtimesTab.focus(); });
    pressKey(runtimesTab, "ArrowLeft");
    expect(appTab.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(appTab);

    pressKey(appTab, "ArrowRight");
    expect(runtimesTab.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(runtimesTab);

    pressKey(runtimesTab, "Home");
    expect(appTab.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(appTab);

    pressKey(appTab, "End");
    expect(runtimesTab.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(runtimesTab);
  });

  it("streams Checking for more..., polls and merges new items while preserving user deselections, then hides indicator", async () => {
    vi.useFakeTimers();
    const { transport } = await mountOpenDialog(
      {
        checkedAt: "2026-12-02T12:00:00.000Z",
        checkingMore: true,
        appAndServers: [makeApp(), makeServer()],
        runtimes: [makeRuntime()],
      },
      { checkingMorePollMs: 50 },
    );
    const dialog = getDialog();

    expect(dialog.querySelector("[data-fleet-checking-more]")?.textContent).toContain("Checking for more...");
    expect(dialog.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 3");

    // Deselect server:studio-mac before poll arrives
    act(() => { getRowCheckbox("server:studio-mac").click(); });
    expect(dialog.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 2");

    await act(async () => { await vi.advanceTimersByTimeAsync(60); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);

    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_check"), {
        checkedAt: "2026-12-02T12:00:02.000Z",
        checkingMore: false,
        appAndServers: [
          makeApp(),
          makeServer(),
          makeServer({ id: "server:mini-2", hostId: "mini-2", hostName: "mini-2" }),
        ],
        runtimes: [
          makeRuntime(),
          makeRuntime({
            id: "runtime:local:claude", hostId: "local", hostName: "MacBook Pro",
            hostSubtitle: undefined, runtime: "claude", runtimeLabel: "Claude",
            currentVersion: "2.1.0", targetVersion: "2.2.0",
          }),
        ],
      } satisfies FleetUpdateCheckResult);
    });
    await flushMicrotasks();

    expect(dialog.querySelector("[data-fleet-checking-more]")).toBeNull();
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("3");
    expect(getTab("runtimes").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");
    expect(getRowCheckbox("server:studio-mac").getAttribute("aria-checked")).toBe("false");
    expect(getRowCheckbox("server:mini-2").getAttribute("aria-checked")).toBe("true");
    expect(dialog.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 4");
  });

  it("checks actionable rows by default across both tabs, decrements Update N, and disables Update 0", async () => {
    await mountOpenDialog({
      checkedAt: "2026-12-02T12:00:00.000Z",
      checkingMore: false,
      appAndServers: [makeApp(), makePrepare()],
      runtimes: [makeRuntime()],
    });
    const dialog = getDialog();
    const applyBtn = dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");

    expect(applyBtn?.textContent).toBe("Update 2");
    expect(applyBtn?.disabled).toBe(false);
    expect(getRowCheckbox("app:local").getAttribute("aria-checked")).toBe("true");

    act(() => { getRowCheckbox("app:local").click(); });
    expect(applyBtn?.textContent).toBe("Update 1");

    act(() => { getTab("runtimes").click(); });
    expect(getRowCheckbox("runtime:cc-04:codex").getAttribute("aria-checked")).toBe("true");
    act(() => { getRowCheckbox("runtime:cc-04:codex").click(); });
    expect(applyBtn?.textContent).toBe("Update 0");
    expect(applyBtn?.disabled).toBe(true);
  });

  it("renders Runtimes tab display names, version deltas, Home-before-Children ordering, badges, and footer note", async () => {
    await mountOpenDialog(makeFullSnapshot(), { initialTab: "runtimes" });
    const dialog = getDialog();
    const rows = Array.from(dialog.querySelectorAll<HTMLElement>("[data-fleet-row]"));

    expect(rows.map((r) => r.getAttribute("data-fleet-row"))).toEqual([
      "runtime:local:opencodex",
      "runtime:cc-04:opencodex",
      "runtime:cc-04:codex",
    ]);
    expect(rows[0]?.textContent).toContain("MacBook Pro");
    expect(rows[0]?.textContent).toContain("Home");
    expect(rows[0]?.textContent).toContain("OpenCodex · 0.11.0 \u2192 0.12.0");

    expect(rows[1]?.textContent).toContain("cc-04 (Cursor Cloud)");
    expect(rows[1]?.textContent).toContain("Child");

    expect(rows[2]?.textContent).toContain("cc-04 (Cursor Cloud)");
    expect(rows[2]?.textContent).toContain("Codex · 0.42.0 \u2192 0.43.1");

    expect(dialog.textContent).toContain(
      "Provider CLIs update in place. OpenCodex updates the Home before its Children.",
    );
  });

  it("renders OpenCodex Sync strip inside Runtimes tab and handles success, partial failure, and error without closing", async () => {
    const { transport, onOpenChange } = await mountOpenDialog(makeFullSnapshot(), {
      initialTab: "runtimes",
    });
    const dialog = getDialog();
    const strip = dialog.querySelector("[data-opencodex-sync-strip]");
    expect(strip?.textContent).toContain(
      "Load OpenCodex's current models into Codex here and on each Child.",
    );
    const syncBtn = dialog.querySelector<HTMLButtonElement>("[data-opencodex-sync-btn]");
    expect(syncBtn?.textContent).toBe("Sync OpenCodex");

    // 1. Success without closing modal
    act(() => { syncBtn?.click(); });
    expect(syncBtn?.disabled).toBe(true);
    expect(syncBtn?.textContent).toContain("Syncing...");

    act(() => {
      transport.replyOk(transport.lastReqId("opencodex_sync"), {
        homeHost: "local", syncedHosts: ["local", "cc-04"], failedHosts: [], modelsLoaded: 14,
      } satisfies OpenCodexSyncResult);
    });
    await flushMicrotasks();
    expect(dialog.querySelector('[data-opencodex-sync-status="succeeded"]')?.textContent).toBe(
      "Loaded 14 models across 2 hosts.",
    );
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();

    // 2. Partial failure
    act(() => { syncBtn?.click(); });
    act(() => {
      transport.replyOk(transport.lastReqId("opencodex_sync"), {
        homeHost: "local", syncedHosts: ["local"],
        failedHosts: [{ host: "cc-04", error: "SSH unreachable" }], modelsLoaded: 14,
      } satisfies OpenCodexSyncResult);
    });
    await flushMicrotasks();
    expect(dialog.querySelector('[data-opencodex-sync-status="partial"]')?.textContent).toBe(
      "Loaded 14 models, but 1 host(s) failed to sync.",
    );

    // 3. RPC error
    act(() => { syncBtn?.click(); });
    act(() => {
      transport.replyError(transport.lastReqId("opencodex_sync"), {
        code: "internal", reason: "sync_failed",
        message: "OpenCodex home daemon unavailable.", retryable: true,
      });
    });
    await flushMicrotasks();
    expect(dialog.querySelector('[data-opencodex-sync-status="failed"]')?.textContent).toBe(
      "OpenCodex home daemon unavailable.",
    );
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });

  it("applies selected updates in Home-before-Children order, shows progress and partial failures, and retries a single failed row", async () => {
    const { transport } = await mountOpenDialog(
      makeFullSnapshot({ appAndServers: [makeApp(), makeServer()] }),
    );
    const dialog = getDialog();
    const applyBtn = dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");
    expect(applyBtn?.textContent).toBe("Update 5");

    act(() => { applyBtn?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["itemIds"]).toEqual([
      "app:local",
      "server:studio-mac",
      "runtime:local:opencodex",
      "runtime:cc-04:opencodex",
      "runtime:cc-04:codex",
    ]);
    expect(dialog.querySelector('[data-fleet-row="app:local"] [data-row-status="updating"]')).not.toBeNull();
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"] [data-row-status="updating"]')).not.toBeNull();
    expect(applyBtn?.disabled).toBe(true);

    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: true,
        results: [
          { id: "app:local", ok: true, status: "succeeded", updatedVersion: "0.25.0" },
          { id: "server:studio-mac", ok: false, status: "failed", error: "SSH connection timed out" },
          { id: "runtime:local:opencodex", ok: true, status: "succeeded", updatedVersion: "0.12.0" },
          { id: "runtime:cc-04:opencodex", ok: false, status: "failed", error: "Child upgrade failed" },
          { id: "runtime:cc-04:codex", ok: true, status: "succeeded", updatedVersion: "0.43.1" },
        ],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();

    expect(dialog.querySelector('[data-fleet-row="app:local"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
    const failedRow = dialog.querySelector('[data-fleet-row="server:studio-mac"]');
    expect(failedRow?.querySelector('[data-row-status="failed"]')?.textContent).toContain("Failed");
    expect(failedRow?.textContent).toContain("SSH connection timed out");

    // Retry ONLY server:studio-mac
    const retryBtn = failedRow?.querySelector<HTMLButtonElement>("[data-row-retry]");
    expect(retryBtn?.textContent).toBe("Retry");
    act(() => { retryBtn?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["itemIds"]).toEqual(["server:studio-mac"]);

    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [{ id: "server:studio-mac", ok: true, status: "succeeded", updatedVersion: "0.25.0" }],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");

    // Retry failed runtime row on Runtimes tab
    act(() => { getTab("runtimes").click(); });
    const failedChild = dialog.querySelector('[data-fleet-row="runtime:cc-04:opencodex"]');
    expect(failedChild?.textContent).toContain("Child upgrade failed");
    act(() => { failedChild?.querySelector<HTMLButtonElement>("[data-row-retry]")?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["itemIds"]).toEqual(["runtime:cc-04:opencodex"]);
    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [{ id: "runtime:cc-04:opencodex", ok: true, status: "succeeded", updatedVersion: "0.12.0" }],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();
    expect(dialog.querySelector('[data-fleet-row="runtime:cc-04:opencodex"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
  });

  it("handles ssh_host_prepare failure, retry, preparing state, Ready (<version>) transition, and decrements tab count", async () => {
    const { transport } = await mountOpenDialog({
      checkedAt: "2026-12-02T12:00:00.000Z",
      checkingMore: false,
      appAndServers: [makeApp(), makePrepare()],
      runtimes: [],
    });
    const dialog = getDialog();
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");

    const prepareBtn = dialog.querySelector<HTMLButtonElement>('[data-ssh-prepare="cc-07"]');
    expect(prepareBtn?.textContent).toBe("Prepare / Install server");

    // First attempt fails
    act(() => { prepareBtn?.click(); });
    const frame = transport.framesOf("ssh_host_prepare").at(-1);
    expect(frame?.["host"]).toBe("cc-07");
    expect(frame?.["hostId"]).toBe("cc-07");
    expect(prepareBtn?.disabled).toBe(true);
    expect(prepareBtn?.textContent).toContain("Preparing...");

    act(() => {
      transport.replyOk(transport.lastReqId("ssh_host_prepare"), {
        host: "cc-07", status: "failed", stage: "install", version: null,
        serverHealthy: false, providersDiagnosed: [], error: "SSH authentication rejected",
      } satisfies SshHostPrepareResult);
    });
    await flushMicrotasks();

    const row = dialog.querySelector('[data-fleet-row="server:cc-07"]');
    expect(row?.textContent).toContain("SSH authentication rejected");
    const retryBtn = row?.querySelector<HTMLButtonElement>('[data-ssh-prepare="cc-07"]');
    expect(retryBtn?.textContent).toBe("Retry");
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");

    // Retry succeeds
    act(() => { retryBtn?.click(); });
    expect(transport.framesOf("ssh_host_prepare")).toHaveLength(2);
    act(() => {
      transport.replyOk(transport.lastReqId("ssh_host_prepare"), {
        host: "cc-07", status: "ready", stage: "ready", version: "0.25.0",
        serverHealthy: true, providersDiagnosed: ["codex"], error: null,
      } satisfies SshHostPrepareResult);
    });
    await flushMicrotasks();

    expect(row?.querySelector('[data-row-status="succeeded"]')?.textContent).toContain("Ready (0.25.0)");
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("1");
  });

  it("closes cleanly on Escape keydown and Cancel button click", async () => {
    const onOpenChange = vi.fn();
    await mountOpenDialog(makeFullSnapshot(), { onOpenChange });
    const dialog = getDialog();

    pressKey(dialog, "Escape");
    expect(onOpenChange).toHaveBeenCalledWith(false);

    onOpenChange.mockClear();
    act(() => { dialog.querySelector<HTMLButtonElement>("[data-fleet-update-cancel]")?.click(); });
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("renders EN and KO parity copy with zero em-dashes across both tabs", async () => {
    await mountOpenDialog(makeFullSnapshot());
    const dialog = getDialog();

    expect(dialog.textContent ?? "").not.toContain("\u2014");
    act(() => { getTab("runtimes").click(); });
    expect(dialog.textContent ?? "").not.toContain("\u2014");

    act(() => { setWebLocaleForTest("ko"); });
    const koRuntimes = dialog.textContent ?? "";
    expect(koRuntimes).toContain("업데이트");
    expect(koRuntimes).toContain("앱 및 서버");
    expect(koRuntimes).toContain("런타임");
    expect(koRuntimes).toContain("OpenCodex의 현재 모델을 이 기기와 각 하위 기기의 Codex에 불러와요.");
    expect(koRuntimes).toContain("OpenCodex 동기화");
    expect(koRuntimes).toContain(
      "프로바이더 CLI는 제자리에서 업데이트해요. OpenCodex는 홈을 먼저 업데이트한 뒤 하위 기기를 업데이트해요.",
    );
    expect(koRuntimes).toContain("취소");
    expect(koRuntimes).toContain("5개 업데이트");
    expect(koRuntimes).not.toContain("\u2014");

    act(() => { getTab("app_and_servers").click(); });
    const koApp = dialog.textContent ?? "";
    expect(koApp).toContain("서버 준비 및 설치");
    expect(koApp).not.toContain("\u2014");
  });
});

describe("ProviderUpdatesAction trigger variants", () => {
  it("hides sidebar trigger when autoCheck returns 0 updates or unsupported", async () => {
    const emptyMount = mountWithHost(<ProviderUpdatesAction variant="sidebar" autoCheck />);
    act(() => {
      emptyMount.transport.replyOk(emptyMount.transport.lastReqId("fleet_update_check"), {
        checkedAt: "2026-12-02T12:00:00.000Z", checkingMore: false, appAndServers: [], runtimes: [],
      } satisfies FleetUpdateCheckResult);
    });
    await flushMicrotasks();
    expect(emptyMount.container.querySelector('[data-fleet-update-trigger="sidebar"]')).toBeNull();

    const unsupportedMount = mountWithHost(<ProviderUpdatesAction variant="sidebar" autoCheck />);
    act(() => {
      unsupportedMount.transport.replyError(
        unsupportedMount.transport.lastReqId("fleet_update_check"),
        { code: "not_available", reason: "unsupported", message: "Not supported.", retryable: false },
      );
    });
    await flushMicrotasks();
    expect(unsupportedMount.container.querySelector('[data-fleet-update-trigger="sidebar"]')).toBeNull();
  });

  it("renders sidebar Update N pill when updates exist and opens modal on click", async () => {
    const { transport, container } = mountWithHost(
      <ProviderUpdatesAction variant="sidebar" autoCheck />,
    );
    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_check"), makeFullSnapshot());
    });
    await flushMicrotasks();

    const pill = container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toContain("Update 6");

    await act(async () => {
      pill?.click();
      await Promise.resolve();
    });
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();
  });

  it("renders button and machines trigger variants and opens modal on click", async () => {
    const buttonMount = mountWithHost(<ProviderUpdatesAction variant="button" />);
    const buttonTrigger = buttonMount.container.querySelector<HTMLButtonElement>(
      '[data-fleet-update-trigger="button"]',
    );
    expect(buttonTrigger?.textContent).toContain("Check updates");
    await act(async () => {
      buttonTrigger?.click();
      await Promise.resolve();
    });
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();

    while (cleanups.length > 1) cleanups.pop()?.();
    document.body.innerHTML = "";

    const machinesMount = mountWithHost(<ProviderUpdatesAction variant="machines" />);
    const machinesTrigger = machinesMount.container.querySelector<HTMLButtonElement>(
      '[data-fleet-update-trigger="machines"]',
    );
    expect(machinesTrigger?.textContent).toContain("Updates");
    await act(async () => {
      machinesTrigger?.click();
      await Promise.resolve();
    });
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();
  });
});
