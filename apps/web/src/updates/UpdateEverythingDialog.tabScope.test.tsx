// @vitest-environment jsdom
// Red->Green verification for P0-5:
// 1. Strict tab-scoped selection, select-all, count, and fleet_update_apply payload (Apps vs Runtimes).
// 2. Hub-first UI guard on the Apps tab blocking standalone Child server updates while Hub is outdated/failed.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import type { DesktopUpdateState } from "../env.d.ts";
import { HostClient } from "../host/client.ts";
import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyResult,
  FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog, type UpdateEverythingDialogProps } from "./UpdateEverythingDialog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type RawFrame = Readonly<Record<string, unknown>>;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: RawFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as RawFrame); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  open() { this.setState("open"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
  framesOf(type: string): RawFrame[] { return this.sent.filter((f) => f["type"] === type); }
  lastReqId(type: string): string {
    const reqId = this.framesOf(type).at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error(`Missing "${type}" frame reqId`);
    return reqId;
  }
  replyOk(reqId: string, value: unknown) {
    this.emit({ type: "command_result", reqId, ok: true, value: value as unknown as CommandValue });
  }
}

const INSTALLED = "0.1.0-nightly.20261205.1";
const NEXT = "0.1.0-nightly.20261206.1";

const makeHubServer = (over: Partial<FleetAppOrServerUpdateItem> = {}): FleetAppOrServerUpdateItem => ({
  id: "local:server",
  kind: "server",
  hostId: "local",
  hostName: "mbp-hub",
  transport: "local",
  currentVersion: INSTALLED,
  targetVersion: NEXT,
  status: "update_available",
  needsPrepare: false,
  error: null,
  isHome: true,
  ...over,
});

const makeChildServer = (
  id: string,
  hostId: string,
  over: Partial<FleetAppOrServerUpdateItem> = {},
): FleetAppOrServerUpdateItem => ({
  id,
  kind: "server",
  hostId,
  hostName: hostId,
  transport: "pen",
  currentVersion: INSTALLED,
  targetVersion: NEXT,
  status: "update_available",
  needsPrepare: false,
  error: null,
  isHome: false,
  ...over,
});

const makeRuntime = (
  id: string,
  hostId: string,
  runtime: string,
  runtimeLabel: string,
  over: Partial<FleetRuntimeUpdateItem> = {},
): FleetRuntimeUpdateItem => ({
  id,
  hostId,
  hostName: hostId === "local" ? "mbp-hub" : hostId,
  isHome: hostId === "local",
  runtime,
  runtimeLabel,
  currentVersion: "1.0.0",
  targetVersion: "1.1.0",
  status: "update_available",
  error: null,
  ...over,
});

const makeCheck = (over: Partial<FleetUpdateCheckResult> = {}): FleetUpdateCheckResult => ({
  checkedAt: "2026-12-06T02:00:00.000Z",
  checkingMore: false,
  appAndServers: [],
  runtimes: [],
  ...over,
});

function desktopState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle",
    pendingUpdate: null,
    recoveryStatus: null,
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    enabled: true,
    status: "up-to-date",
    channel: "nightly",
    currentVersion: INSTALLED,
    availableVersion: null,
    downloadedVersion: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: "2026-12-06T01:59:00.000Z",
    message: null,
    errorContext: null,
    canRetry: false,
    pendingRestartReason: null,
    ...over,
  };
}

const cleanups: Array<() => void> = [];

function installBridge(initial: DesktopUpdateState) {
  let push: ((next: DesktopUpdateState) => void) | null = null;
  const result = (state: DesktopUpdateState) => ({ accepted: true, completed: false, state });
  const bridge = {
    getUpdateState: vi.fn(async () => initial),
    onUpdateState: vi.fn((listener: (next: DesktopUpdateState) => void) => {
      push = listener;
      return () => { push = null; };
    }),
    checkForUpdate: vi.fn(async () => ({ checked: true, state: initial })),
    downloadUpdate: vi.fn(async () => result(initial)),
    installUpdate: vi.fn(async () => result(initial)),
    setInstallPolicy: vi.fn(async (installPolicy: DesktopUpdateState["installPolicy"]) => ({
      ...initial,
      installPolicy,
    })),
  };
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: bridge });
  cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
  return { bridge, push: (next: DesktopUpdateState) => act(() => { push?.(next); }) };
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function mountOpenDialog(
  snapshot: FleetUpdateCheckResult,
  props: Partial<UpdateEverythingDialogProps> = {},
) {
  const transport = new ScriptedTransport();
  let entries: OutboxEntry[] = [];
  const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
  const client = new HostClient(transport, { outbox, cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} {...props} />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => {
    transport.replyOk(transport.lastReqId("fleet_update_check"), snapshot);
  });
  await flushMicrotasks();
  return { transport, client };
}

const getTab = (tab: "app_and_servers" | "runtimes") =>
  document.querySelector<HTMLButtonElement>(`[data-fleet-tab="${tab}"]`)!;
const getApplyBtn = () =>
  document.querySelector<HTMLButtonElement>("[data-fleet-update-apply]")!;
const getRowCheckbox = (rowId: string) =>
  document.querySelector<HTMLElement>(`[data-fleet-row="${rowId}"] [data-slot="checkbox"]`)!;
const getSelectAllCheckbox = () =>
  document.querySelector<HTMLElement>('[data-fleet-select-all] [data-slot="checkbox"]')!;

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

describe("UpdateEverythingDialog tab-scoped updates & Hub-first guard", () => {
  it("opens on a staged app update before other runtimes without overriding the user's tab", async () => {
    const { push } = installBridge(desktopState({ status: "ready", preStaged: true, stagedVersion: NEXT, availableVersion: NEXT }));
    await mountOpenDialog(makeCheck({ runtimes: [makeRuntime("runtime:local:codex", "local", "codex", "Codex")] }));
    expect(getTab("app_and_servers").getAttribute("aria-selected")).toBe("true");
    act(() => { getTab("runtimes").click(); });
    push(desktopState({ status: "ready", preStaged: true, stagedVersion: NEXT, availableVersion: NEXT }));
    expect(getTab("runtimes").getAttribute("aria-selected")).toBe("true");
  });
  it("Apps tab apply sends ONLY serverIds and zero runtimeIds even when runtimes are checked on the other tab", async () => {
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
        makeChildServer("server:cc-01", "cc-01"),
        makeChildServer("server:studio-mac", "studio-mac"),
      ],
      runtimes: [
        makeRuntime("runtime:local:codex", "local", "codex", "Codex"),
        makeRuntime("runtime:cc-01:claude", "cc-01", "claude", "Claude"),
      ],
    });
    const { transport } = await mountOpenDialog(snapshot);

    // Starts on App & servers tab: footer counts ONLY the 2 servers, NOT the 2 runtimes.
    expect(getTab("app_and_servers").getAttribute("aria-selected")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Select-all on Apps tab toggles ONLY Apps/servers without touching Runtimes.
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Clicking Apply on Apps tab sends ONLY serverIds, zero runtimeIds.
    act(() => { getApplyBtn().click(); });
    const frame = transport.framesOf("fleet_update_apply").at(-1)!;
    expect(frame["serverIds"]).toEqual(["server:cc-01", "server:studio-mac"]);
    expect(frame["runtimeIds"]).toEqual([]);

    // Resolve server updates, then verify Runtimes tab still has its 2 checked items untouched.
    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [
          { id: "server:cc-01", ok: true, status: "succeeded", updatedVersion: NEXT },
          { id: "server:studio-mac", ok: true, status: "succeeded", updatedVersion: NEXT },
        ],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();
    expect(getApplyBtn()).toBeNull();

    act(() => { getTab("runtimes").click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");
    expect(getApplyBtn().disabled).toBe(false);
  });

  it("Runtimes tab apply sends ONLY runtimeIds and zero serverIds even when servers are checked on the other tab", async () => {
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
        makeChildServer("server:cc-01", "cc-01"),
        makeChildServer("server:studio-mac", "studio-mac"),
      ],
      runtimes: [
        makeRuntime("runtime:local:codex", "local", "codex", "Codex"),
        makeRuntime("runtime:cc-01:claude", "cc-01", "claude", "Claude"),
      ],
    });
    const { transport } = await mountOpenDialog(snapshot, { initialTab: "runtimes" });

    // On Runtimes tab: footer counts ONLY the 2 runtimes, NOT the 2 servers.
    expect(getTab("runtimes").getAttribute("aria-selected")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Select-all on Runtimes tab clears ONLY runtimes; the empty selection has no apply action.
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");

    // Clicking Apply on Runtimes tab sends ONLY runtimeIds, zero serverIds.
    act(() => { getApplyBtn().click(); });
    const frame = transport.framesOf("fleet_update_apply").at(-1)!;
    expect(frame["serverIds"]).toEqual([]);
    expect(frame["runtimeIds"]).toEqual(["runtime:cc-01:claude", "runtime:local:codex"]);

    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [
          { id: "runtime:cc-01:claude", ok: true, status: "succeeded", updatedVersion: "1.1.0" },
          { id: "runtime:local:codex", ok: true, status: "succeeded", updatedVersion: "1.1.0" },
        ],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();
    expect(getApplyBtn()).toBeNull();

    // Switching back to Apps tab: both servers are still checked and ready.
    act(() => { getTab("app_and_servers").click(); });
    expect(getApplyBtn().textContent).toBe("Update 2");
    expect(getApplyBtn().disabled).toBe(false);
  });

  it("blocks Child server updates when the Desktop App Hub has an available or downloaded update, and unlocks once Hub is up to date", async () => {
    const { bridge, push } = installBridge(
      desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100 }),
    );
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
        makeChildServer("server:cc-01", "cc-01"),
      ],
      runtimes: [makeRuntime("runtime:cc-01:codex", "cc-01", "codex", "Codex")],
    });
    const { transport } = await mountOpenDialog(snapshot);

    // Hub-first banner visible; Child server checkbox disabled; footer restarts Desktop App instead of updating Child.
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("false");
    expect(getApplyBtn().textContent).toBe("Restart to update");

    await act(async () => { getApplyBtn().click(); });
    expect(bridge.installUpdate).toHaveBeenCalledTimes(1);
    expect(transport.framesOf("fleet_update_apply")).toHaveLength(0);

    // Switching to Runtimes tab must NOT show Desktop App's "Restart to update" and still allows updating runtimes.
    act(() => { getTab("runtimes").click(); });
    expect(getApplyBtn().textContent).toBe("Update 1");
    act(() => { getSelectAllCheckbox().click(); });
    expect(getApplyBtn()).toBeNull();

    // Back to Apps tab: once Desktop App becomes up-to-date, Child server unlocks.
    act(() => { getTab("app_and_servers").click(); });
    push(desktopState({ status: "up-to-date", currentVersion: NEXT }));
    await flushMicrotasks();
    expect(document.querySelector("[data-fleet-hub-first-guard]")).toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).not.toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 1");
  });

  it.each(["error_disk_space", "error_permission", "error_translocated_or_readonly", "timeout_stalled"] as const)(
    "keeps Child server updates blocked while the Desktop App Hub update failed with %s",
    async (status) => {
      installBridge(desktopState({ status, errorContext: "download", availableVersion: NEXT, canRetry: true }));
      const snapshot = makeCheck({
        appAndServers: [
          makeHubServer({ status: "up_to_date", currentVersion: NEXT, targetVersion: NEXT }),
          makeChildServer("server:cc-01", "cc-01"),
        ],
      });
      await mountOpenDialog(snapshot);
      expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
      expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    },
  );

  it("blocks Child server updates while Hub server has an available or failed update, and unlocks Child after Hub succeeds", async () => {
    const snapshot = makeCheck({
      appAndServers: [
        makeHubServer(),
        makeChildServer("server:cc-01", "cc-01"),
      ],
      runtimes: [makeRuntime("runtime:cc-01:codex", "cc-01", "codex", "Codex")],
    });
    const { transport } = await mountOpenDialog(snapshot);

    // Hub server is selectable; Child server is guarded/disabled.
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("local:server").getAttribute("aria-checked")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("false");
    expect(getApplyBtn().textContent).toBe("Update 1");

    // Clicking Apply updates ONLY Hub server, NOT Child and NOT runtimes.
    act(() => { getApplyBtn().click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["local:server"]);
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["runtimeIds"]).toEqual([]);

    // Hub update FAILS -> Child MUST remain blocked.
    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [{ id: "local:server", ok: false, status: "failed", error: "Hub restart timed out" }],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();
    expect(document.querySelector("[data-fleet-hub-first-guard]")).not.toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).toBe("true");

    // Retry Hub and succeed -> Child immediately unlocks and can now be applied.
    act(() => {
      document.querySelector<HTMLButtonElement>('[data-fleet-row="local:server"] [data-row-retry]')?.click();
    });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["local:server"]);
    act(() => {
      transport.replyOk(transport.lastReqId("fleet_update_apply"), {
        openCodexOrderEnforced: false,
        results: [{ id: "local:server", ok: true, status: "succeeded", updatedVersion: NEXT }],
      } satisfies FleetUpdateApplyResult);
    });
    await flushMicrotasks();

    expect(document.querySelector("[data-fleet-hub-first-guard]")).toBeNull();
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-disabled")).not.toBe("true");
    expect(getRowCheckbox("server:cc-01").getAttribute("aria-checked")).toBe("true");
    expect(getApplyBtn().textContent).toBe("Update 1");

    act(() => { getApplyBtn().click(); });
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["serverIds"]).toEqual(["server:cc-01"]);
    expect(transport.framesOf("fleet_update_apply").at(-1)?.["runtimeIds"]).toEqual([]);
  });
});
