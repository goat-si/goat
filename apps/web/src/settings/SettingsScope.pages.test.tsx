// @vitest-environment jsdom
import { Suspense, act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, HostSettings, MachineRef } from "@goat2/contracts-rs";
import { GeneralSettingsScreen, SkillsMcpSettingsScreen, StorageSettingsScreen, V1Boundary, V1I18n } from "../surfaces.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";
import { MemorySettingsMain } from "./MemorySettingsPage.tsx";
import { DEFAULT_HOST_SETTINGS, saveScopedHostSettings } from "./scopedHostSettings.ts";
import {
  resolveSettingsMachineScope,
  SettingsScopeProvider,
  SettingsScopeSentence,
  type SettingsMachineScopeContextValue,
} from "./settingsScope.tsx";
import { registerSettingsScopeToast } from "./settingsScopeToast.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const TS = "2026-12-04T00:00:00.000Z";

const machineRow = (machine: MachineRef, remote = false) => ({
  status: { machine, state: "online" as const, path: remote ? ("direct" as const) : null, directRoute: null, lastSeenAt: remote ? TS : null },
  cached: false,
});

const TWO_MACHINE_FLEET: FleetSnapshot = { machines: [machineRow(MAC_A), machineRow(MAC_B, true)] };

const mergeSettings = (cur: HostSettings, patch: Partial<HostSettings>): HostSettings => ({
  ...cur,
  ...patch,
  ...(patch.storageCleanup ? { storageCleanup: { ...cur.storageCleanup, ...patch.storageCleanup } } : {}),
});

interface TransportOpts {
  localSettings?: Partial<HostSettings>;
  remoteSettingsData?: Partial<HostSettings>;
  remoteSettingsCap?: boolean;
  failRemoteWriteMessage?: string | null;
  fleet?: FleetSnapshot;
  onSend?: (frame: ClientFrame, transport: MultiMachineSettingsTransport) => boolean;
}

class MultiMachineSettingsTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();
  private localSettings: HostSettings;
  private remoteSettingsData: HostSettings;
  private remoteSettingsCap: boolean;
  private failRemoteWriteMessage: string | null;
  private fleet: FleetSnapshot;
  private onSend?: TransportOpts["onSend"];
  private localSubId: string | null = null;
  private remoteSubId: string | null = null;
  pendingReplies = 0;

  constructor(opts: TransportOpts = {}) {
    this.localSettings = { ...DEFAULT_HOST_SETTINGS, ...(opts.localSettings ?? {}) };
    this.remoteSettingsData = { ...DEFAULT_HOST_SETTINGS, ...(opts.remoteSettingsData ?? {}) };
    this.remoteSettingsCap = opts.remoteSettingsCap ?? true;
    this.failRemoteWriteMessage = opts.failRemoteWriteMessage ?? null;
    this.fleet = opts.fleet ?? TWO_MACHINE_FLEET;
    this.onSend = opts.onSend;
  }

  scheduleReply(fn: () => void): void {
    this.pendingReplies += 1;
    queueMicrotask(() => {
      try {
        fn();
      } finally {
        this.pendingReplies -= 1;
      }
    });
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (this.onSend?.(frame, this)) return;
    if (frame.type === "subscribe_host_status") {
      this.scheduleReply(() =>
        this.emit({
          type: "host_status",
          subId: frame.subId,
          pressure: { level: "ok", since: TS, reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: this.remoteSettingsCap,
          keepAwakeWhileAgentsWork: true,
        } as unknown as HostFrame),
      );
      return;
    }
    if (frame.type === "subscribe_fleet_summary") {
      this.scheduleReply(() => this.emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown" } as unknown as HostFrame));
      return;
    }
    if (frame.type === "subscribe_fleet") {
      this.scheduleReply(() => this.emit({ type: "fleet", subId: frame.subId, snapshot: this.fleet }));
      return;
    }
    if (frame.type === "subscribe_settings") {
      const remote = frame.machine?.nodeId === MAC_B.nodeId;
      if (remote) this.remoteSubId = frame.subId;
      else this.localSubId = frame.subId;
      const settings = remote ? this.remoteSettingsData : this.localSettings;
      this.scheduleReply(() => this.emit({ type: "settings", subId: frame.subId, settings, externalMcpInjectionEnabled: true }));
      return;
    }
    if (frame.type === "update_settings") {
      const targetRemote = frame.machine?.nodeId === MAC_B.nodeId;
      if (targetRemote && this.failRemoteWriteMessage) {
        this.scheduleReply(() =>
          this.emit({
            type: "command_result",
            reqId: frame.reqId,
            ok: false,
            error: { code: "unavailable", reason: "remote_unreachable", message: this.failRemoteWriteMessage ?? "Mac B refused", retryable: true },
          }),
        );
        return;
      }
      const { type: _type, reqId, clientRequestId: _cid, machine: _m, ...patch } = frame;
      if (targetRemote) this.remoteSettingsData = mergeSettings(this.remoteSettingsData, patch as Partial<HostSettings>);
      else this.localSettings = mergeSettings(this.localSettings, patch as Partial<HostSettings>);
      const subId = targetRemote ? this.remoteSubId : this.localSubId;
      const settings = targetRemote ? this.remoteSettingsData : this.localSettings;
      this.scheduleReply(() => {
        if (subId) this.emit({ type: "settings", subId, settings, externalMcpInjectionEnabled: true });
        this.emit({ type: "command_result", reqId, ok: true, value: {} });
      });
      return;
    }
    if (frame.type === "forge_providers") {
      this.scheduleReply(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeProviders: [] } }));
      return;
    }
    if (frame.type === "subscribe_storage_cleanup" || frame.type === "subscribe_memory") {
      this.scheduleReply(() => this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Not available in test" }));
      return;
    }
    if (frame.type === "rescan_global_skills") {
      this.scheduleReply(() =>
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { globalSkills: { globalSkillsDir: "/tmp/skills", skills: [] } } }),
      );
    }
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameListeners.add(cb);
    return () => this.frameListeners.delete(cb);
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }
  close(): void { this.state = "closed"; }
  emit(frame: HostFrame): void { for (const cb of [...this.frameListeners]) cb(frame); }
}

const cleanups: Array<() => void> = [];
let originalMatchMedia: typeof window.matchMedia;
let originalResizeObserver: typeof globalThis.ResizeObserver;

class StubResizeObserver implements ResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

beforeEach(() => {
  originalMatchMedia = window.matchMedia;
  originalResizeObserver = globalThis.ResizeObserver;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) =>
      ({ matches: false, media: query, onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList,
  });
  globalThis.ResizeObserver = StubResizeObserver;
  document.body.innerHTML = "";
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: originalMatchMedia });
  globalThis.ResizeObserver = originalResizeObserver;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function waitForUi<T>(fn: () => T, timeout = 5000): Promise<T> {
  return vi.waitFor(
    async () => {
      await act(async () => { await Promise.resolve(); });
      return fn();
    },
    { timeout, interval: 10 },
  );
}

async function waitForSettledTransport(transport: MultiMachineSettingsTransport, requiredTypes: ReadonlyArray<ClientFrame["type"]>): Promise<void> {
  await waitForUi(() => {
    for (const type of requiredTypes) expect(transport.sent.some((f) => f.type === type)).toBe(true);
    expect(transport.pendingReplies).toBe(0);
  });
  await act(async () => { await Promise.resolve(); });
}

function mountScopedPage(opts: {
  pathname: string;
  initialScopeMachine?: string | null;
  transportOpts?: TransportOpts;
  transport?: MultiMachineSettingsTransport;
  client?: HostClient;
  children: ReactNode;
}) {
  const transport = opts.transport ?? new MultiMachineSettingsTransport(opts.transportOpts);
  const client = opts.client ?? new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  let setScope: (next: string | null) => void = () => {};

  function Harness() {
    const [selected, setSelected] = useState<string | null>(opts.initialScopeMachine ?? null);
    setScope = setSelected;
    return (
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(TS), desktop: false, build: null }}>
          <SettingsScopeProvider pathname={opts.pathname} selectedMachineId={selected} onSelectMachine={setSelected}>
            <Suspense fallback={null}>{opts.children}</Suspense>
          </SettingsScopeProvider>
        </HostProvider>
      </V1I18n>
    );
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(<Harness />));
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    container.remove();
  });
  return { container, transport, client, setScope: (next: string | null) => act(() => setScope(next)) };
}

describe("Settings machine scope across all host-backed pages", () => {
  it("hides SettingsScopeSentence on device-only pages (Appearance, Shortcuts, SnapShots, Voice) and older hosts", async () => {
    for (const pathname of ["/settings/appearance", "/settings/keybindings", "/settings/snap-shot", "/settings/voice"]) {
      const { container, transport } = mountScopedPage({ pathname, children: <SettingsScopeSentence /> });
      await waitForSettledTransport(transport, ["subscribe_host_status", "subscribe_fleet"]);
      expect(container.querySelector("[data-settings-scope-sentence]"), pathname).toBeNull();
    }
    const older = mountScopedPage({ pathname: "/settings/general", transportOpts: { remoteSettingsCap: false }, children: <SettingsScopeSentence /> });
    await waitForSettledTransport(older.transport, ["subscribe_host_status", "subscribe_fleet"]);
    expect(older.container.querySelector("[data-settings-scope-sentence]")).toBeNull();
  });

  it("General: switching to Mac B loads Mac B values and writes strictly to Mac B; All environments fans out and toasts partial failure", async () => {
    const toasts: Array<{ type: string; title: string; description?: string }> = [];
    registerSettingsScopeToast((type, title, description) => toasts.push({ type, title, ...(description ? { description } : {}) }));
    const { container, transport } = mountScopedPage({
      pathname: "/settings/general",
      transportOpts: { localSettings: { keepAwakeWhileAgentsWork: true }, remoteSettingsData: { keepAwakeWhileAgentsWork: false }, failRemoteWriteMessage: "Mac B is offline" },
      children: <V1Boundary><GeneralSettingsScreen /></V1Boundary>,
    });

    const keepAwakeSwitch = await waitForUi(() => {
      const sentence = container.querySelector("[data-settings-scope-sentence]");
      expect(sentence?.textContent).toContain("Applying settings across");
      expect(sentence?.textContent).toContain("All environments");
      const sw = container.querySelector<HTMLButtonElement>('#keep-awake-while-agents-work [role="switch"]');
      expect(sw).not.toBeNull();
      expect(sw?.hasAttribute("data-disabled")).toBe(false);
      return sw;
    });

    act(() => keepAwakeSwitch?.click());
    await waitForUi(() => {
      const fanOutFrames = transport.sent.filter((f) => f.type === "update_settings");
      expect(fanOutFrames).toHaveLength(2);
      expect(fanOutFrames.some((f) => f.machine === undefined)).toBe(true);
      expect(fanOutFrames.some((f) => f.machine?.nodeId === MAC_B.nodeId)).toBe(true);
      expect(toasts.at(-1)).toMatchObject({ type: "error", title: "Setting saved on some environments" });
      expect(toasts.at(-1)?.description).toContain("Could not save on Mac B: Mac B is offline");
      expect(toasts.at(-1)?.description).toContain("Saved on Mac A.");
    });

    act(() => container.querySelector<HTMLButtonElement>("[data-settings-scope-trigger]")?.click());
    const macBOption = await waitForUi(() => {
      const opt = container.querySelector<HTMLButtonElement>(`[data-settings-scope-option="${MAC_B.nodeId}"]`);
      expect(opt).not.toBeNull();
      return opt;
    });
    act(() => macBOption?.click());
    await waitForUi(() => {
      expect(container.querySelector("[data-settings-scope-sentence]")?.textContent).toContain("Applying settings on");
      expect(container.querySelector<HTMLButtonElement>('#keep-awake-while-agents-work [role="switch"]')?.getAttribute("aria-checked")).toBe("false");
    });
  });

  it.each([
    { name: "disables watch policy writes to an older remote host", supported: false },
    { name: "enables watch policy writes only for a supporting target", supported: true },
  ])("$name", async ({ supported }) => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/source-control",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: { remoteSettingsData: supported ? { pullRequestWatchPolicySupported: true } : {} },
      children: <SourceControlSettingsMain />,
    });
    const select = await waitForUi(() => {
      const el = container.querySelector<HTMLSelectElement>('select[aria-label="Failed checks"]');
      expect(el).not.toBeNull();
      expect(el?.disabled).toBe(!supported);
      if (!supported) expect(container.querySelector("[data-watch-policy]")?.textContent).toContain("Update this host");
      return el;
    });
    act(() => {
      if (select) {
        select.value = "ignore";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    });
    if (!supported) {
      expect(transport.sent.filter((f) => f.type === "update_settings")).toHaveLength(0);
    } else {
      await waitForUi(() =>
        expect(transport.sent.filter((f) => f.type === "update_settings")).toEqual([
          expect.objectContaining({ machine: MAC_B, pullRequestWatchPolicy: expect.objectContaining({ checksFailed: "ignore" }) }),
        ]),
      );
    }
  });

  it.each([
    {
      name: "Source Control: switching to Mac B hides local forge discovery and toggles worktree default on Mac B only",
      pathname: "/settings/source-control",
      localSettings: { newWorktreesStartFromOrigin: true } as Partial<HostSettings>,
      remoteSettingsData: { newWorktreesStartFromOrigin: false } as Partial<HostSettings>,
      render: () => <SourceControlSettingsMain />,
      switchSelector: 'button[role="switch"]',
      initialChecked: "false",
      checkView: (c: HTMLElement) => expect(c.querySelector("[data-forge-providers-remote-only]")).not.toBeNull(),
      checkWrites: (writes: ClientFrame[]) => {
        expect(writes).toHaveLength(1);
        expect(writes[0]).toMatchObject({ type: "update_settings", newWorktreesStartFromOrigin: true, machine: MAC_B });
      },
    },
    {
      name: "Computer use: switching to Mac B edits computerUseEnabled & cursor settings on Mac B and hides local macOS permissions",
      pathname: "/settings/computer-use",
      localSettings: { computerUseEnabled: true, showAgentCursor: true } as Partial<HostSettings>,
      remoteSettingsData: { computerUseEnabled: false, showAgentCursor: false } as Partial<HostSettings>,
      render: () => <ComputerUseSettingsMain />,
      switchSelector: 'button[role="switch"][aria-label="Enable Computer Use"]',
      initialChecked: "false",
      checkView: (c: HTMLElement) => {
        expect(c.querySelector("[data-cua-remote-only]")).not.toBeNull();
        expect(c.querySelector("[data-cua-helper-card]")).toBeNull();
      },
      checkWrites: (writes: ClientFrame[]) =>
        expect(writes.some((f) => f.type === "update_settings" && f.computerUseEnabled === true && f.machine?.nodeId === MAC_B.nodeId)).toBe(true),
    },
    {
      name: "Storage: switching to Mac B edits worktree retention rules on Mac B and shows Mac B's free space and cleanup",
      pathname: "/settings/storage",
      localSettings: { storageCleanup: { ...DEFAULT_HOST_SETTINGS.storageCleanup, worktreeOnMerge: true } } as Partial<HostSettings>,
      remoteSettingsData: { storageCleanup: { ...DEFAULT_HOST_SETTINGS.storageCleanup, worktreeOnMerge: false } } as Partial<HostSettings>,
      render: () => <V1Boundary><StorageSettingsScreen /></V1Boundary>,
      switchSelector: '[role="switch"][aria-label="Delete merged worktrees"]',
      initialChecked: "false",
      checkView: (c: HTMLElement) => {
        expect(c.querySelector("[data-disk-usage-remote]")).not.toBeNull();
        expect(c.querySelector("[data-cleanup-remote]")?.textContent).toContain("Mac B");
      },
      checkWrites: (writes: ClientFrame[]) =>
        expect(writes.some((f) => f.type === "update_settings" && f.storageCleanup?.worktreeOnMerge === true && f.machine?.nodeId === MAC_B.nodeId)).toBe(true),
    },
    {
      name: "Skills & MCP: switching to Mac B edits agent tools settings on Mac B and shows remote-only notices for local MCP/skills folders",
      pathname: "/settings/integrations",
      localSettings: { enableAgentThemeWrites: false } as Partial<HostSettings>,
      remoteSettingsData: { enableAgentThemeWrites: true } as Partial<HostSettings>,
      render: () => <V1Boundary><SkillsMcpSettingsScreen /></V1Boundary>,
      switchSelector: '#agent-tools [role="switch"]',
      initialChecked: "true",
      checkView: (c: HTMLElement) => {
        expect(c.querySelector("[data-mcp-remote-only]")).not.toBeNull();
        expect(c.querySelector("[data-global-skills-remote-only]")).not.toBeNull();
      },
      checkWrites: (writes: ClientFrame[]) =>
        expect(writes.some((f) => f.type === "update_settings" && f.enableAgentThemeWrites === false && f.machine?.nodeId === MAC_B.nodeId)).toBe(true),
    },
    {
      name: "Memory: switching to Mac B edits all remote HostSettings memory toggles on Mac B only",
      pathname: "/settings/memory",
      localSettings: { memoryEnabled: true, memorySyncEnabled: false } as Partial<HostSettings>,
      remoteSettingsData: { memoryEnabled: false, memorySyncEnabled: true } as Partial<HostSettings>,
      render: () => <MemorySettingsMain />,
      switchSelector: 'button[role="switch"][aria-label="Use memory in conversations"]',
      initialChecked: "false",
      checkView: (c: HTMLElement) => {
        expect(c.querySelector("[data-memory-remote-settings]")).not.toBeNull();
        expect(c.querySelector("[data-memory-remote-only]")).not.toBeNull();
      },
      checkWrites: (writes: ClientFrame[]) =>
        expect(writes.some((f) => f.type === "update_settings" && f.memoryEnabled === true && f.machine?.nodeId === MAC_B.nodeId)).toBe(true),
    },
  ])("$name", async ({ pathname, localSettings, remoteSettingsData, render, switchSelector, initialChecked, checkView, checkWrites }) => {
    const { container, transport } = mountScopedPage({
      pathname,
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: { localSettings, remoteSettingsData },
      children: render(),
    });
    const sw = await waitForUi(() => {
      checkView(container);
      const el = container.querySelector<HTMLElement>(switchSelector);
      expect(el?.getAttribute("aria-checked")).toBe(initialChecked);
      return el;
    });
    act(() => sw?.click());
    await waitForUi(() => checkWrites(transport.sent.filter((f) => f.type === "update_settings")));
  });

  it("renders the remote Memory and Source Control views from the ko catalog", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    try {
      const memory = mountScopedPage({
        pathname: "/settings/memory",
        initialScopeMachine: MAC_B.nodeId,
        transportOpts: { remoteSettingsData: { memoryEnabled: false } },
        children: <MemorySettingsMain />,
      });
      await waitForUi(() => {
        expect(memory.container.querySelector("[data-memory-remote-settings]")?.textContent).toContain("대화에서 메모리 사용");
        expect(memory.container.querySelector("[data-memory-remote-only]")?.textContent).toContain("위 설정은 Mac B에 적용돼요.");
      });
      const sourceControl = mountScopedPage({
        pathname: "/settings/source-control",
        initialScopeMachine: MAC_B.nodeId,
        transportOpts: { remoteSettingsData: { newWorktreesStartFromOrigin: false } },
        children: <SourceControlSettingsMain />,
      });
      await waitForUi(() =>
        expect(sourceControl.container.querySelector("[data-forge-providers-remote-only]")?.textContent).toBe(
          "Git CLI 감지는 Mac B에서 직접 해요. 아래 워크트리 기본값은 Mac B에 적용돼요.",
        ),
      );
    } finally {
      setWebLocaleForTest(null);
    }
  });

  it("P1 regression: remote-only single-machine fleet and incomplete transitions fail closed and never write bare local update_settings", async () => {
    const sentCommands: Array<Record<string, unknown>> = [];
    const fakeClient = {
      command: async (body: Record<string, unknown>) => {
        sentCommands.push(body);
        return { type: "command_result" as const, reqId: "r1", ok: true as const, value: {} };
      },
    } as unknown as Pick<HostClient, "command">;
    const remoteOnlyMachines = [{ nodeId: MAC_B.nodeId, name: MAC_B.name, ref: MAC_B, isLocal: false, online: true, state: "online" as const }];

    const runSave = (
      machines: typeof remoteOnlyMachines,
      fleetLoaded: boolean,
      remoteSettingsSupported: boolean | null,
    ) => {
      const resolved = resolveSettingsMachineScope({ pathname: "/settings/general", selectedMachineId: MAC_B.nodeId, machines, fleetLoaded, remoteSettingsSupported });
      const ctx: SettingsMachineScopeContextValue = {
        pathname: "/settings/general", ...resolved, remoteSettingsSupported, machines, selectedMachineId: MAC_B.nodeId, selectMachine: () => {},
      };
      return { resolved, outcome: saveScopedHostSettings(fakeClient, ctx, { newWorktreesStartFromOrigin: false }) };
    };

    const storage = { pathname: "/settings/memory-storage", tab: "storage", machines: remoteOnlyMachines, fleetLoaded: true, remoteSettingsSupported: true };
    expect(resolveSettingsMachineScope({ ...storage, selectedMachineId: null }).scope).toMatchObject({ isLocal: false, remoteMachine: MAC_B });
    expect(resolveSettingsMachineScope({ ...storage, selectedMachineId: "" }).scope).toMatchObject({ isLocal: true, remoteMachine: null });
    const single = runSave(remoteOnlyMachines, true, true);
    expect(single.resolved.visible).toBe(true);
    expect(single.resolved.scope).toMatchObject({ kind: "environment", isLocal: false, remoteMachine: MAC_B });
    await single.outcome;
    expect(sentCommands).toHaveLength(1);
    expect(sentCommands[0]).toMatchObject({ type: "update_settings", machine: MAC_B, newWorktreesStartFromOrigin: false });

    sentCommands.length = 0;
    const pending = runSave([], false, null);
    expect(pending.resolved.scope.kind).toBe("loading");
    expect((await pending.outcome).ok).toBe(false);
    expect(sentCommands).toHaveLength(0);

    const older = runSave(remoteOnlyMachines, true, false);
    expect(older.resolved.scope.kind).toBe("unavailable");
    expect((await older.outcome).ok).toBe(false);
    expect(sentCommands).toHaveLength(0);
  });

  it("P1 regression: A save pending -> switch to B -> switch back to A -> new A save ignores late old A response", async () => {
    const deferredUpdates: Array<{ reqId: string; value: boolean; reply: (ok: boolean) => void }> = [];
    const { container, setScope } = mountScopedPage({
      pathname: "/settings/general",
      initialScopeMachine: MAC_A.nodeId,
      transportOpts: {
        localSettings: { keepAwakeWhileAgentsWork: true },
        remoteSettingsData: { keepAwakeWhileAgentsWork: false },
        onSend: (frame, t) => {
          if (frame.type !== "update_settings") return false;
          const reqId = frame.reqId;
          deferredUpdates.push({
            reqId,
            value: frame.keepAwakeWhileAgentsWork === true,
            reply: (ok) =>
              t.emit(
                ok
                  ? { type: "command_result", reqId, ok: true, value: {} }
                  : { type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "stale_failed", message: "Stale A save failed", retryable: true } },
              ),
          });
          return true;
        },
      },
      children: <V1Boundary><GeneralSettingsScreen /></V1Boundary>,
    });

    const sw = () => container.querySelector<HTMLButtonElement>('#keep-awake-while-agents-work [role="switch"]');
    await waitForUi(() => {
      expect(sw()?.getAttribute("aria-checked")).toBe("true");
      expect(sw()?.hasAttribute("data-disabled")).toBe(false);
    });
    act(() => sw()?.click());
    await waitForUi(() => expect(deferredUpdates).toHaveLength(1));
    const staleSaveA = deferredUpdates[0];

    setScope(MAC_B.nodeId);
    await waitForUi(() => expect(sw()?.getAttribute("aria-checked")).toBe("false"));
    setScope(MAC_A.nodeId);
    await waitForUi(() => expect(sw()?.getAttribute("aria-checked")).toBe("true"));

    act(() => sw()?.click());
    await waitForUi(() => expect(deferredUpdates).toHaveLength(2));
    act(() => deferredUpdates[1]?.reply(true));
    await waitForUi(() => expect(sw()?.getAttribute("aria-checked")).toBe("false"));

    act(() => staleSaveA?.reply(false));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(sw()?.getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).not.toContain("Stale A save failed");
  });

  it("P1 regression: remote-only All environments fleet on Memory targets listed remotes only and never writes to local host", async () => {
    const macC: MachineRef = { nodeId: "node-mac-c", name: "Mac C" };
    const transport = new MultiMachineSettingsTransport({
      localSettings: { memoryEnabled: true },
      remoteSettingsData: { memoryEnabled: false },
      fleet: { machines: [machineRow(MAC_B, true), machineRow(macC, true)] },
      onSend: (frame, t) => {
        if (frame.type === "update_settings" && frame.machine?.nodeId === macC.nodeId) {
          t.scheduleReply(() => t.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} }));
          return true;
        }
        return false;
      },
    });
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    await waitForSettledTransport(transport, ["subscribe_host_status"]);
    const { container } = mountScopedPage({ pathname: "/settings/memory", transport, client, children: <MemorySettingsMain /> });

    const memSwitch = await waitForUi(() => {
      expect(container.querySelector("[data-memory-remote-settings]")).not.toBeNull();
      const sw = container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Use memory in conversations"]');
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    expect(transport.sent.filter((f) => f.type === "subscribe_memory")).toHaveLength(0);
    act(() => memSwitch?.click());

    await waitForUi(() => {
      const writes = transport.sent.filter((f) => f.type === "update_settings");
      expect(writes).toHaveLength(2);
      expect(writes.every((f) => f.machine !== undefined)).toBe(true);
      expect(writes.map((f) => f.machine?.nodeId).sort()).toEqual([MAC_B.nodeId, macC.nodeId].sort());
    });
  });
});
