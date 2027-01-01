// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandError } from "@goat2/contracts-rs";
import clientFrameSchema from "@goat2/contracts-rs/schema/ClientFrame.schema.json";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
  OpenCodexSyncResult,
  SshHostPrepareResult,
} from "../host/fleetUpdateRpc.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProviderUpdatesAction } from "../components/ProviderUpdatesAction.tsx";
import { ProviderUpdatesTriggerCore } from "./ProviderUpdatesTrigger.tsx";
import { UpdateEverythingDialog, type UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";
import {
  type DialogFixture, setupDialog, flushMicrotasks, getRowCheckbox, getTab, makeApp, makeCheck,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeAll(() => ProviderUpdatesTriggerCore.preload());
beforeEach(() => {
  dialogFixture = setupDialog({ legacyMedia: true });
});
afterEach(() => {
  vi.useRealTimers();
  dialogFixture.cleanup();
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
  const mounted = dialogFixture.mountWithHost(
    <UpdateEverythingDialog open={true} onOpenChange={onOpenChange} {...props} />,
  );
  await mounted.transport.replyAndFlush("fleet_update_check", snapshot);
  return { ...mounted, onOpenChange };
}
describe("UpdateEverythingDialog", () => {
  it("publishes partial machine counts while retaining tab row counts", async () => {
    vi.useFakeTimers();
    const onSnapshotChange = vi.fn();
    const app = makeApp();
    const runtime = makeRuntime({ hostId: "local", hostName: "MacBook Pro" });
    const { transport } = await mountOpenDialog(makeCheck({ checkingMore: true, appAndServers: [app] }), {
      onSnapshotChange,
    });
    expect(onSnapshotChange).toHaveBeenLastCalledWith(expect.anything(), { appAndServers: 1, runtimes: 0, total: 1 });
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [app], runtimes: [runtime] }));
    expect(onSnapshotChange).toHaveBeenLastCalledWith(expect.anything(), { appAndServers: 1, runtimes: 1, total: 1 });
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("1");
    expect(getTab("runtimes").querySelector("[data-fleet-tab-count]")?.textContent).toBe("1");
  });
  it("sends a closed host apply frame scoped to the active tab and displays the host's apply results", async () => {
    const { transport } = await mountOpenDialog(makeFullSnapshot({ appAndServers: [makeApp(), makeServer()] }));
    const dialog = getDialog();
    act(() => { dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")?.click(); });
    const frame = transport.framesOf("fleet_update_apply").at(-1)!;
    const schema = clientFrameSchema.oneOf.find((entry) => entry.properties.type.const === "fleet_update_apply")!;
    expect(schema.additionalProperties).toBe(false);
    expect(Object.keys(frame).filter((key) => !(key in schema.properties))).toEqual([]);
    expect(frame["serverIds"]).toEqual(["app:local"]);
    expect(frame["runtimeIds"]).toEqual([]);
    await transport.replyAndFlush("fleet_update_apply", {
      fleetUpdateApply: {
        openCodexOrderEnforced: false,
        servers: [{ id: "app:local", host: "local", target: "desktop", status: "updated", fromVersion: "0.24.0", toVersion: "0.25.0", openCodexRole: null }],
        runtimes: [], succeeded: 1, failed: 0, skipped: 0,
      },
    });
    expect(dialog.querySelector('[data-fleet-row="app:local"] [data-row-status="succeeded"]')).not.toBeNull();
    act(() => { dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: ["server:studio-mac"], runtimeIds: [] });
    await transport.replyAndFlush("fleet_update_apply", {
      fleetUpdateApply: {
        openCodexOrderEnforced: false,
        servers: [{ id: "server:studio-mac", host: "studio-mac", target: "server", status: "failed", openCodexRole: null, error: "Host refused update" }],
        runtimes: [], succeeded: 0, failed: 1, skipped: 0,
      },
    });
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"]')?.textContent).toContain("Host refused update");
    act(() => { getTab("runtimes").click(); });
    act(() => { dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: [], runtimeIds: ["runtime:local:opencodex", "runtime:cc-04:opencodex", "runtime:cc-04:codex"] });
    await transport.replyAndFlush("fleet_update_apply", {
      fleetUpdateApply: {
        openCodexOrderEnforced: true, servers: [],
        runtimes: [
          { id: "runtime:local:opencodex", host: "local", target: "opencodex", status: "already_current", openCodexRole: "home" },
          { id: "runtime:cc-04:opencodex", host: "cc-04", target: "opencodex", status: "skipped", openCodexRole: "child", error: "Home failed" },
          { id: "runtime:cc-04:codex", host: "cc-04", target: "codex", status: "updated", openCodexRole: null },
        ], succeeded: 1, failed: 1, skipped: 1,
      },
    });
    expect(dialog.querySelector('[data-fleet-row="runtime:local:opencodex"] [data-row-status="skipped"]')).not.toBeNull();
    expect(dialog.querySelector('[data-fleet-row="runtime:cc-04:opencodex"]')?.textContent).toContain("Home failed");
  });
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
    const hubUpToDate = makeApp({ status: "up_to_date", currentVersion: "0.25.0", targetVersion: "0.25.0" });
    const { transport } = await mountOpenDialog(
      makeCheck({ checkingMore: true, appAndServers: [hubUpToDate, makeServer()], runtimes: [makeRuntime()] }),
      {},
    );
    const dialog = getDialog();
    expect(dialog.querySelector("[data-fleet-checking-more]")?.textContent).toContain("Checking for more...");
    expect(dialog.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 1");
    // Deselect server:studio-mac before poll arrives
    act(() => { getRowCheckbox("server:studio-mac").click(); });
    expect(dialog.querySelector("[data-fleet-update-apply]")).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    await transport.replyAndFlush("fleet_update_check", makeCheck({
      checkedAt: "2026-12-02T12:00:02.000Z",
      appAndServers: [hubUpToDate, makeServer(), makeServer({ id: "server:mini-2", hostId: "mini-2", hostName: "mini-2" })],
      runtimes: [
        makeRuntime(),
        makeRuntime({
          id: "runtime:local:claude", hostId: "local", hostName: "MacBook Pro",
          hostSubtitle: undefined, runtime: "claude", runtimeLabel: "Claude",
          currentVersion: "2.1.0", targetVersion: "2.2.0",
        }),
      ],
    }));
    expect(dialog.querySelector("[data-fleet-checking-more]")).toBeNull();
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");
    expect(getTab("runtimes").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");
    expect(getRowCheckbox("server:studio-mac").getAttribute("aria-checked")).toBe("false");
    expect(getRowCheckbox("server:mini-2").getAttribute("aria-checked")).toBe("true");
    expect(dialog.querySelector("[data-fleet-update-apply]")?.textContent).toBe("Update 1");
  });
  it("checks actionable rows by default per tab, decrements tab-scoped Update N, and hides the action for an empty selection", async () => {
    await mountOpenDialog(makeCheck({ appAndServers: [makeApp(), makePrepare()], runtimes: [makeRuntime()] }));
    const dialog = getDialog();
    const applyBtn = () => dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");
    expect(applyBtn()?.textContent).toBe("Update 1");
    expect(applyBtn()?.disabled).toBe(false);
    expect(getRowCheckbox("app:local").getAttribute("aria-checked")).toBe("true");
    act(() => { getRowCheckbox("app:local").click(); });
    expect(applyBtn()).toBeNull();
    act(() => { getTab("runtimes").click(); });
    expect(applyBtn()?.textContent).toBe("Update 1");
    expect(applyBtn()?.disabled).toBe(false);
    expect(getRowCheckbox("runtime:cc-04:codex").getAttribute("aria-checked")).toBe("true");
    act(() => { getRowCheckbox("runtime:cc-04:codex").click(); });
    expect(applyBtn()).toBeNull();
  });
  it("renders Runtimes tab display names, version deltas, Home-before-Children ordering, badges, and contextual sync controls", async () => {
    await mountOpenDialog(makeFullSnapshot(), { initialTab: "runtimes" });
    const dialog = getDialog();
    const rows = Array.from(dialog.querySelectorAll<HTMLElement>("[data-fleet-row]"));
    expect(rows.map((r) => r.getAttribute("data-fleet-row"))).toEqual([
      "runtime:local:opencodex",
      "runtime:cc-04:opencodex",
      "runtime:cc-04:codex",
    ]);
    const header = (host: string) => dialog.querySelector('[data-fleet-machine="' + host + '"] [data-fleet-machine-header]')?.textContent;
    expect(header("local")).toMatch(/MacBook Pro.*Home/su);
    expect(rows[0]?.textContent).toMatch(/OpenCodex.*0\.11\.0 \u2192 0\.12\.0/su);
    expect(header("cc-04")).toMatch(/cc-04 \(Cursor Cloud\).*Child/su);
    expect(rows[2]?.textContent).toMatch(/Codex.*0\.42\.0 \u2192 0\.43\.1/su);

    expect(dialog.textContent).not.toContain(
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

    await transport.replyAndFlush("opencodex_sync", {
      homeHost: "local", syncedHosts: ["local", "cc-04"], failedHosts: [], deferredHosts: [], unknownHosts: [], modelsLoaded: 14,
    } satisfies OpenCodexSyncResult);
    expect(dialog.querySelector('[data-opencodex-sync-status="succeeded"]')?.textContent).toBe(
      "Loaded 14 models across 2 hosts.",
    );
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();

    // 2. Partial failure (singular & plural)
    act(() => { syncBtn?.click(); });
    await transport.replyAndFlush("opencodex_sync", {
      homeHost: "local", syncedHosts: ["local"],
      failedHosts: [{ host: "cc-04", error: "SSH unreachable" }], deferredHosts: [], unknownHosts: [], modelsLoaded: 14,
    } satisfies OpenCodexSyncResult);
    expect(dialog.querySelector('[data-opencodex-sync-status="partial"]')?.textContent).toBe(
      "Loaded 14 models, but 1 host failed to sync.",
    );

    act(() => { syncBtn?.click(); });
    await transport.replyAndFlush("opencodex_sync", {
      homeHost: "local", syncedHosts: ["local"],
      failedHosts: [
        { host: "cc-04", error: "SSH unreachable" },
        { host: "cc-05", error: "Timed out" },
      ], deferredHosts: [], unknownHosts: [],
      modelsLoaded: 14,
    } satisfies OpenCodexSyncResult);
    expect(dialog.querySelector('[data-opencodex-sync-status="partial"]')?.textContent).toBe(
      "Loaded 14 models, but 2 hosts failed to sync.",
    );

    // 3. RPC error
    act(() => { syncBtn?.click(); });
    await transport.failAndFlush("opencodex_sync", {
      code: "internal", reason: "sync_failed",
      message: "OpenCodex home daemon unavailable.", retryable: true,
    });
    expect(dialog.querySelector('[data-opencodex-sync-status="failed"]')?.textContent).toBe(
      "OpenCodex home daemon unavailable.",
    );
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });

  it("applies selected updates per tab in Hub-first and Home-before-Children order, shows progress and partial failures, and retries a single failed row", async () => {
    const { transport } = await mountOpenDialog(makeFullSnapshot({ appAndServers: [makeApp(), makeServer()] }));
    const dialog = getDialog();
    const applyBtn = () => dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");
    expect(applyBtn()?.textContent).toBe("Update 1");
    act(() => { applyBtn()?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: ["app:local"], runtimeIds: [] });
    expect(dialog.querySelector('[data-fleet-row="app:local"] [data-row-status="updating"]')).not.toBeNull();
    expect(applyBtn()?.disabled).toBe(true);
    await transport.replyAndFlush("fleet_update_apply", { openCodexOrderEnforced: false, results: [{ id: "app:local", ok: true, status: "succeeded", updatedVersion: "0.25.0" }] } satisfies FleetUpdateApplyResult);
    expect(dialog.querySelector('[data-fleet-row="app:local"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
    act(() => { applyBtn()?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: ["server:studio-mac"], runtimeIds: [] });
    await transport.replyAndFlush("fleet_update_apply", { openCodexOrderEnforced: false, results: [{ id: "server:studio-mac", ok: false, status: "failed", error: "SSH connection timed out" }] } satisfies FleetUpdateApplyResult);
    const failedRow = dialog.querySelector('[data-fleet-row="server:studio-mac"]');
    expect(failedRow?.querySelector('[data-row-status="failed"]')?.textContent).toContain("Failed");
    expect(failedRow?.textContent).toContain("SSH connection timed out");
    const retryBtn = failedRow?.querySelector<HTMLButtonElement>("[data-row-retry]");
    expect(retryBtn?.textContent).toBe("Retry");
    act(() => { retryBtn?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: ["server:studio-mac"], runtimeIds: [] });
    await transport.replyAndFlush("fleet_update_apply", { openCodexOrderEnforced: false, results: [{ id: "server:studio-mac", ok: true, status: "succeeded", updatedVersion: "0.25.0" }] } satisfies FleetUpdateApplyResult);
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
    act(() => { getTab("runtimes").click(); });
    expect(applyBtn()?.textContent).toBe("Update 3");
    act(() => { applyBtn()?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: [], runtimeIds: ["runtime:local:opencodex", "runtime:cc-04:opencodex", "runtime:cc-04:codex"] });
    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: true,
      results: [
        { id: "runtime:local:opencodex", ok: true, status: "succeeded", updatedVersion: "0.12.0" },
        { id: "runtime:cc-04:opencodex", ok: false, status: "failed", error: "Child upgrade failed" },
        { id: "runtime:cc-04:codex", ok: true, status: "succeeded", updatedVersion: "0.43.1" },
      ],
    } satisfies FleetUpdateApplyResult);
    const failedChild = dialog.querySelector('[data-fleet-row="runtime:cc-04:opencodex"]');
    expect(failedChild?.textContent).toContain("Child upgrade failed");
    act(() => { failedChild?.querySelector<HTMLButtonElement>("[data-row-retry]")?.click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)).toMatchObject({ serverIds: [], runtimeIds: ["runtime:cc-04:opencodex"] });
    await transport.replyAndFlush("fleet_update_apply", { openCodexOrderEnforced: false, results: [{ id: "runtime:cc-04:opencodex", ok: true, status: "succeeded", updatedVersion: "0.12.0" }] } satisfies FleetUpdateApplyResult);
    expect(dialog.querySelector('[data-fleet-row="runtime:cc-04:opencodex"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
  });

  it("shows the host's refusal and allows the selected row to be retried", async () => {
    const { transport } = await mountOpenDialog(makeCheck({ appAndServers: [makeServer()] }));
    const dialog = getDialog();
    act(() => { dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")?.click(); });
    await transport.failAndFlush("fleet_update_apply", {
      code: "unavailable", reason: "refused", message: "Update is disabled on this host.", retryable: true,
    });
    expect(dialog.querySelector("[data-fleet-apply-error]")?.textContent).toBe("Update is disabled on this host.");
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"] [data-row-retry]')).not.toBeNull();
  });

  it("handles ssh_host_prepare failure, retry, preparing state, Ready (<version>) transition, and decrements tab count", async () => {
    const { transport } = await mountOpenDialog(makeCheck({ appAndServers: [makeApp(), makePrepare()] }));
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

    await transport.replyAndFlush("ssh_host_prepare", {
      host: "cc-07", status: "failed", stage: "install", version: null,
      serverHealthy: false, providersDiagnosed: [], error: "SSH authentication rejected",
    } satisfies SshHostPrepareResult);

    const row = dialog.querySelector('[data-fleet-row="server:cc-07"]');
    expect(row?.textContent).toContain("SSH authentication rejected");
    const retryBtn = row?.querySelector<HTMLButtonElement>('[data-ssh-prepare="cc-07"]');
    expect(retryBtn?.textContent).toBe("Retry");
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");

    // Retry succeeds
    act(() => { retryBtn?.click(); });
    expect(transport.framesOf("ssh_host_prepare")).toHaveLength(2);
    await transport.replyAndFlush("ssh_host_prepare", {
      host: "cc-07", status: "ready", stage: "ready", version: "0.25.0",
      serverHealthy: true, providersDiagnosed: ["codex"], error: null,
    } satisfies SshHostPrepareResult);

    expect(row?.querySelector('[data-row-status="succeeded"]')?.textContent).toContain("Ready (0.25.0)");
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("1");
  });

  it("keeps ssh_host_prepare row in updating state with live stage when host returns status installing", async () => {
    const { transport } = await mountOpenDialog(makeCheck({ appAndServers: [makeApp(), makePrepare()] }));
    const dialog = getDialog();
    act(() => { dialog.querySelector<HTMLButtonElement>('[data-ssh-prepare="cc-07"]')?.click(); });
    await transport.replyAndFlush("ssh_host_prepare", {
      host: "cc-07", status: "installing", stage: "Downloading goat-server 0.25.0...",
      version: null, serverHealthy: false, providersDiagnosed: [], error: null,
    } satisfies SshHostPrepareResult);

    const row = dialog.querySelector('[data-fleet-row="server:cc-07"]');
    expect(row?.textContent).toContain("Downloading goat-server 0.25.0...");
    expect(row?.textContent).not.toContain("Failed");
    expect(row?.textContent).not.toContain("Retry");
    expect(row?.querySelector('[role="alert"]')).toBeNull();
    const btn = row?.querySelector<HTMLButtonElement>('[data-ssh-prepare="cc-07"]');
    expect(btn?.disabled).toBe(true);
    expect(btn?.textContent).toContain("Preparing...");
    expect(getTab("app_and_servers").querySelector("[data-fleet-tab-count]")?.textContent).toBe("2");
  });

  it("stops checkingMore spinner with inline warning on poll failure without clearing existing items", async () => {
    vi.useFakeTimers();
    const { transport } = await mountOpenDialog(
      makeCheck({ checkingMore: true, appAndServers: [makeApp()], runtimes: [makeRuntime()] }),
      {},
    );
    const dialog = getDialog();
    expect(dialog.querySelector("[data-fleet-checking-more]")).not.toBeNull();

    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    await transport.failAndFlush("fleet_update_check", {
      code: "internal", reason: "poll_failed", message: "Remote host unreachable", retryable: true,
    });

    expect(dialog.querySelector("[data-fleet-checking-more]")).toBeNull();
    expect(dialog.querySelector('[data-fleet-row="app:local"]')).not.toBeNull();
    const warning = dialog.querySelector("[data-fleet-check-warning]");
    expect(warning?.textContent).toContain("Remote host unreachable");
    const checkAgainBtn = warning?.querySelector<HTMLButtonElement>("button");
    expect(checkAgainBtn?.textContent).toContain("Check again");

    await act(async () => { await vi.advanceTimersByTimeAsync(150); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);

    act(() => { checkAgainBtn?.click(); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(3);
    expect(transport.framesOf("fleet_update_check").at(-1)?.["force"]).toBe(true);
  });

  it("shows a timed out host and retries only that host without losing completed rows", async () => {
    vi.useFakeTimers();
    const { transport } = await mountOpenDialog(makeCheck({
      appAndServers: [makeApp()],
      timedOutHosts: ["slow-box"],
      errors: [{ host: "slow-box", error: "Slow Box did not answer in 30 s" }],
    }), {});
    const dialog = getDialog();
    const timeout = dialog.querySelector('[data-fleet-timeout="slow-box"]');
    expect(timeout?.textContent).toContain("Slow Box did not answer in 30 s");
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(1);
    act(() => { timeout?.querySelector<HTMLButtonElement>("button")?.click(); });
    expect(transport.framesOf("fleet_update_check").at(-1)).toMatchObject({ force: true, hosts: ["slow-box"] });
    await transport.replyAndFlush("fleet_update_check", {
      checkedAt: "2026-12-02T12:01:00Z", checkingMore: false, runtimes: [],
      appAndServers: [{ id: "slow-box:server", host: "slow-box", machineLabel: "Slow Box", kind: "host_server", currentVersion: "1.0", availableVersion: "2.0", selectable: true, updateAvailable: true }],
    });
    expect(dialog.querySelector('[data-fleet-timeout="slow-box"]')).toBeNull();
    expect(dialog.querySelector('[data-fleet-row="app:local"]')).not.toBeNull();
    expect(dialog.querySelector('[data-fleet-row="slow-box:server"]')?.textContent).toContain("Slow Box");
  });

  it("continues checkingMore retries after the first three", async () => {
    vi.useFakeTimers();
    const snapshot = makeCheck({ checkingMore: true, appAndServers: [makeApp()] });
    const { transport } = await mountOpenDialog(snapshot);
    for (const delay of [5000, 15000, 60000]) {
      await act(async () => { await vi.advanceTimersByTimeAsync(delay); });
      await transport.replyAndFlush("fleet_update_check", snapshot);
    }
    expect(transport.framesOf("fleet_update_check")).toHaveLength(4);
    expect(getDialog().querySelector("[data-fleet-checking-more]")).not.toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(60000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(5);
  });

  it("shows Still running + Check status without Retry on unknown_outcome and renders Skipped for ok skipped items", async () => {
    const serverA = makeServer({ id: "server:alpha", hostId: "alpha", hostName: "alpha" });
    const serverB = makeServer();
    const { transport } = await mountOpenDialog(makeCheck({ appAndServers: [serverA, serverB] }));
    const dialog = getDialog();
    const applyBtn = () => dialog.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");

    // 1. Apply times out with unknown_outcome
    act(() => { applyBtn()?.click(); });
    await transport.failAndFlush("fleet_update_apply", {
      code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false,
    });

    expect(dialog.querySelector("[data-fleet-apply-unknown]")).not.toBeNull();
    expect(dialog.querySelector("[data-row-retry]")).toBeNull();
    const firstRow = dialog.querySelector('[data-fleet-row="server:alpha"]');
    expect(firstRow?.querySelector('[data-row-status="unknown_outcome"]')?.textContent).toContain("Still running");
    const checkStatusBtn = firstRow?.querySelector<HTMLButtonElement>("[data-row-check-status]");
    expect(checkStatusBtn?.textContent).toBe("Check status");

    // Clicking Check status sends a fresh force: true fleet_update_check
    act(() => { checkStatusBtn?.click(); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    expect(transport.framesOf("fleet_update_check").at(-1)?.["force"]).toBe(true);
    await transport.replyAndFlush("fleet_update_check",
      makeCheck({ checkedAt: "2026-12-02T12:01:00.000Z", appAndServers: [serverA, serverB] }),
    );
    expect(dialog.querySelector("[data-fleet-apply-unknown]")).toBeNull();

    // 2. Apply returns ok: true + status: "skipped" for one item
    act(() => { applyBtn()?.click(); });
    await transport.replyAndFlush("fleet_update_apply", {
      openCodexOrderEnforced: false,
      results: [
        { id: "server:alpha", ok: true, status: "skipped", previousVersion: "0.25.0", updatedVersion: "0.25.0", error: null },
        { id: "server:studio-mac", ok: true, status: "succeeded", updatedVersion: "0.25.0" },
      ],
    } satisfies FleetUpdateApplyResult);

    expect(firstRow?.querySelector('[data-row-status="skipped"]')?.textContent).toBe("Skipped");
    expect(firstRow?.querySelector('[data-row-status="failed"]')).toBeNull();
    expect(firstRow?.querySelector("[data-row-retry]")).toBeNull();
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"] [data-row-status="succeeded"]')?.textContent).toContain("Updated");
  });

  it("queues a force check behind an in-flight check", async () => {
    const { transport } = dialogFixture.mountWithHost(
      <UpdateEverythingDialog open={true} onOpenChange={vi.fn()} initialCheck={makeCheck()} />,
    );
    const dialog = getDialog();
    act(() => { dialog.querySelector<HTMLButtonElement>('[data-fleet-refresh]')?.click(); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(1);
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeApp({ id: "app:stale" })] }));
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    expect(transport.framesOf("fleet_update_check")[1]?.["force"]).toBe(true);
    expect(dialog.querySelector('[data-fleet-row="app:stale"]')).toBeNull();
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeServer()] }));
    expect(dialog.querySelector('[data-fleet-row="server:studio-mac"]')).not.toBeNull();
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
    expect(koRuntimes).not.toContain(
      "프로바이더 CLI는 제자리에서 업데이트해요. OpenCodex는 홈을 먼저 업데이트한 뒤 하위 기기를 업데이트해요.",
    );
    expect(koRuntimes).toContain("취소");
    expect(koRuntimes).toContain("3개 업데이트");
    expect(koRuntimes).not.toContain("\u2014");

    act(() => { getTab("app_and_servers").click(); });
    const koApp = dialog.textContent ?? "";
    expect(koApp).toContain("서버 준비 및 설치");
    expect(koApp).not.toContain("\u2014");
  });
});

function mountSidebar() {
  const { transport, container } = dialogFixture.mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
  const trigger = () => container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
  return { transport, trigger };
}

describe("ProviderUpdatesAction trigger variants", () => {
  it("retains a settled badge through reconnect failure but hides it if support is withdrawn", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeApp()] }));
    expect(trigger()?.textContent).toBe("1");
    act(() => { transport.close(); });
    expect(trigger()?.textContent).toBe("1");
    act(() => { transport.open(); });
    await transport.failAndFlush("fleet_update_check", { code: "internal", reason: "failed", message: "Failed", retryable: true });
    expect(trigger()?.textContent).toBe("1");
    act(() => { transport.close(); transport.open(); });
    await transport.failAndFlush("fleet_update_check", { code: "not_available" as CommandError["code"], reason: "unsupported", message: "Not supported.", retryable: false });
    expect(trigger()).toBeNull();
  });

  it("keeps the partial badge across reconnect and transient failure until a newer answer", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    await transport.replyAndFlush("fleet_update_check", makeCheck({ checkingMore: true, appAndServers: [makeApp()] }));
    expect(trigger()?.textContent).toBe("1");
    act(() => { transport.close(); });
    expect(trigger()?.textContent).toBe("1");
    act(() => { transport.open(); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    await transport.failAndFlush("fleet_update_check", { code: "internal", reason: "failed", message: "Failed", retryable: true });
    expect(trigger()?.textContent).toBe("1");
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(3);
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeApp(), makeServer()] }));
    expect(trigger()?.textContent).toBe("2");
  });

  it("renders confirmed targets after a timeout and adds a recovered target", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    const local = { id: "local:server", host: "local", machineLabel: "Local", platform: "linux", isLocal: true, kind: "host_server", currentVersion: "1", availableVersion: "2", updateAvailable: true, selectable: true };
    const remote = { ...local, id: "ssh:remote:server", host: "remote", machineLabel: "Remote", isLocal: false };
    await transport.replyAndFlush("fleet_update_check", { checkedAt: "", checkingMore: true, appAndServers: [local], runtimes: [] });
    expect(trigger()?.textContent).toBe("1");
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    await transport.replyAndFlush("fleet_update_check", { checkedAt: "", checkingMore: false, appAndServers: [local], runtimes: [], timedOutHosts: ["remote"], errors: [{ host: "remote", error: "timeout" }] });
    expect(trigger()?.textContent).toBe("1");
    await act(async () => { trigger()?.click(); await Promise.resolve(); });
    await transport.replyAndFlush("fleet_update_check", { checkedAt: "", checkingMore: false, appAndServers: [local, remote], runtimes: [] });
    expect(trigger()?.textContent).toBe("2");
    act(() => { document.querySelector<HTMLButtonElement>("[data-fleet-update-close]")?.click(); });
    await flushMicrotasks(2);
    expect(transport.framesOf("fleet_update_check")).toHaveLength(3);
  });
  it("shows partial counts and counts distinct actionable machines", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    const partial = makeCheck({ checkingMore: true, appAndServers: [makeApp()] });
    await transport.replyAndFlush("fleet_update_check", partial);
    expect(trigger()?.textContent).toBe("1");

    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
    const settled = makeCheck({
      appAndServers: [makeApp(), makeServer(), makePrepare()],
      runtimes: [makeRuntime({ hostId: "local" })],
    });
    await transport.replyAndFlush("fleet_update_check", settled);
    expect(trigger()?.textContent).toBe("2");
  });

  it("shows and updates a partial badge through five minutes until the round settles", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    const one = makeCheck({ checkingMore: true, appAndServers: [makeApp()] });
    const two = makeCheck({ checkingMore: true, appAndServers: [makeApp(), makeServer(), makePrepare()] });
    await transport.replyAndFlush("fleet_update_check", one);
    expect(trigger()?.textContent).toBe("1");
    for (const [index, delay] of [5_000, 15_000, 60_000, 60_000, 60_000, 60_000, 60_000].entries()) {
      await act(async () => { await vi.advanceTimersByTimeAsync(delay); });
      expect(transport.framesOf("fleet_update_check")).toHaveLength(index + 2);
      await transport.replyAndFlush("fleet_update_check", index === 6 ? { ...two, checkingMore: false } : two);
      expect(trigger()?.textContent).toBe("2");
    }
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(8);
  });

  it("fails closed across all entry points before confirmation and when unsupported, then renders on ok check", async () => {
    for (const variant of ["button", "machines", "settingsRow", "sidebar"] as const) {
      const gated = dialogFixture.mountWithHost(<ProviderUpdatesAction variant={variant} />);
      expect(gated.container.querySelector(`[data-fleet-update-trigger="${variant}"]`)).toBeNull();
      await gated.transport.failAndFlush("fleet_update_check", {
        code: "not_available" as CommandError["code"], reason: "unsupported", message: "Not supported.", retryable: false,
      });
      expect(gated.container.querySelector(`[data-fleet-update-trigger="${variant}"]`)).toBeNull();
      dialogFixture.resetMountedRoots();
    }

    // Sidebar stays hidden when supported check returns 0 updates
    const emptySidebar = dialogFixture.mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
    await emptySidebar.transport.replyAndFlush("fleet_update_check", makeCheck());
    expect(emptySidebar.container.querySelector('[data-fleet-update-trigger="sidebar"]')).toBeNull();
    dialogFixture.resetMountedRoots();

    // Supported check renders every variant cleanly and opens the modal on click
    const cases = [
      { variant: "button" as const, snapshot: makeCheck(), text: "Check updates" },
      { variant: "machines" as const, snapshot: makeCheck(), text: "Updates" },
      { variant: "settingsRow" as const, snapshot: makeCheck(), text: "Check updates" },
      { variant: "sidebar" as const, snapshot: makeFullSnapshot(), text: "3" },
    ];
    for (const entry of cases) {
      const mounted = dialogFixture.mountWithHost(<ProviderUpdatesAction variant={entry.variant} />);
      await mounted.transport.replyAndFlush("fleet_update_check", entry.snapshot);
      const trigger = mounted.container.querySelector<HTMLButtonElement>(`[data-fleet-update-trigger="${entry.variant}"]`);
      expect(trigger).not.toBeNull();
      expect(trigger?.textContent).toContain(entry.text);
      if (entry.variant === "settingsRow") expect(mounted.container.textContent).toContain("Fleet & runtime updates");
      await act(async () => { trigger?.click(); await Promise.resolve(); });
      expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();
      dialogFixture.resetMountedRoots();
    }
  });

  it("waits for transport.open() on cold start before probing fleet_update_check and rendering sidebar Update N pill", async () => {
    vi.useFakeTimers();
    const { transport, container } = dialogFixture.mountWithHost(<ProviderUpdatesAction variant="sidebar" />, { open: false });
    expect(transport.state).toBe("connecting");
    expect(transport.framesOf("fleet_update_check")).toHaveLength(0);
    expect(container.querySelector('[data-fleet-update-trigger="sidebar"]')).toBeNull();

    act(() => { transport.open(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(20); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(1);

    await transport.replyAndFlush("fleet_update_check", makeFullSnapshot());

    const pill = container.querySelector<HTMLButtonElement>('[data-fleet-update-trigger="sidebar"]');
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toBe("3");
    expect(pill?.getAttribute("aria-label")).toBe("Updates available: 3");

    await act(async () => { pill?.click(); await Promise.resolve(); });
    expect(document.querySelector("[data-fleet-update-dialog]")).not.toBeNull();
  });

  it("retains the settled count through a partial refresh", async () => {
    vi.useFakeTimers();
    const { transport, trigger } = mountSidebar();
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeApp()] }));
    expect(trigger()?.textContent).toBe("1");
    await act(async () => { trigger()?.click(); await Promise.resolve(); });
    await transport.replyAndFlush("fleet_update_check", makeCheck({ checkingMore: true }));
    expect(trigger()?.textContent).toBe("1");
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    await transport.replyAndFlush("fleet_update_check", makeCheck({ appAndServers: [makeApp()], timedOutHosts: ["remote"] }));
    expect(trigger()?.textContent).toBe("1");
    act(() => { document.querySelector<HTMLButtonElement>("[data-fleet-update-close]")?.click(); });
    await flushMicrotasks(2);
    expect(transport.framesOf("fleet_update_check")).toHaveLength(3);
    expect(trigger()?.textContent).toBe("1");
    const requests = transport.framesOf("fleet_update_check").length;
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(requests);
  });

  it("shares one check across five rail remounts and an open dialog", async () => {
    vi.useFakeTimers();
    const { transport, render: renderHost } = dialogFixture.createHost();
    const render = (show: boolean, dialog = false) => renderHost(
      <>
        {show && <ProviderUpdatesAction variant="sidebar" />}
        {dialog && <UpdateEverythingDialog open={true} onOpenChange={vi.fn()} />}
      </>,
    );
    for (let i = 0; i < 5; i++) { render(true); render(false); }
    render(true, true);
    expect(transport.framesOf("fleet_update_check")).toHaveLength(1);
    await transport.replyAndFlush("fleet_update_check", makeCheck({ checkingMore: true }));
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(2);
  });

  it("retains the partial badge after a failed poll and retries", async () => {
    vi.useFakeTimers();
    const { transport, container } = dialogFixture.mountWithHost(<ProviderUpdatesAction variant="sidebar" />);
    await transport.replyAndFlush("fleet_update_check", makeCheck({ checkingMore: true, appAndServers: [makeApp()] }));
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    await transport.failAndFlush("fleet_update_check", { code: "internal", reason: "failed", message: "Failed", retryable: true });
    expect(container.querySelector('[data-fleet-update-trigger="sidebar"]')?.textContent).toBe("1");
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(transport.framesOf("fleet_update_check")).toHaveLength(3);
  });
});
