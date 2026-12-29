// @vitest-environment jsdom
// Screen-level tests for machine-scoped settings across General, Storage, Source Control, Computer use,
// Skills & MCP, Memory, "All environments" fan-out partial failure toasts, and device-only hiding.
import { Suspense, act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  FleetSnapshot,
  HostFrame,
  HostSettings,
  MachineRef,
} from "@goat2/contracts-rs";
import {
  GeneralSettingsScreen,
  SkillsMcpSettingsScreen,
  StorageSettingsScreen,
  V1Boundary,
  V1I18n,
} from "../surfaces.ts";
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

const TWO_MACHINE_FLEET: FleetSnapshot = {
  machines: [
    {
      status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null },
      cached: false,
    },
    {
      status: {
        machine: MAC_B,
        state: "online",
        path: "direct",
        directRoute: null,
        lastSeenAt: "2026-12-04T00:00:00.000Z",
      },
      cached: false,
    },
  ],
};

class MultiMachineSettingsTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();
  private localSettings: HostSettings;
  private remoteSettingsData: HostSettings;
  private remoteSettingsCap: boolean;
  private failRemoteWriteMessage: string | null;
  private localSubId: string | null = null;
  private remoteSubId: string | null = null;
  pendingReplies = 0;
  protected scheduleReply(fn: () => void): void {
    this.pendingReplies += 1;
    queueMicrotask(() => {
      try {
        fn();
      } finally {
        this.pendingReplies -= 1;
      }
    });
  }
  constructor(opts: {
    localSettings?: Partial<HostSettings>;
    remoteSettingsData?: Partial<HostSettings>;
    remoteSettingsCap?: boolean;
    failRemoteWriteMessage?: string | null;
  } = {}) {
    this.localSettings = { ...DEFAULT_HOST_SETTINGS, ...(opts.localSettings ?? {}) };
    this.remoteSettingsData = { ...DEFAULT_HOST_SETTINGS, ...(opts.remoteSettingsData ?? {}) };
    this.remoteSettingsCap = opts.remoteSettingsCap ?? true;
    this.failRemoteWriteMessage = opts.failRemoteWriteMessage ?? null;
  }
  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_host_status") {
      this.scheduleReply(() =>
        this.emit({
          type: "host_status",
          subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: this.remoteSettingsCap,
          keepAwakeWhileAgentsWork: true,
        } as unknown as HostFrame),
      );
      return;
    }
    if (frame.type === "subscribe_fleet_summary") { this.scheduleReply(() => this.emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown" } as unknown as HostFrame)); return; }
    if (frame.type === "subscribe_fleet") { this.scheduleReply(() => this.emit({ type: "fleet", subId: frame.subId, snapshot: TWO_MACHINE_FLEET })); return; }
    if (frame.type === "subscribe_settings") {
      if (frame.machine?.nodeId === MAC_B.nodeId) {
        this.remoteSubId = frame.subId;
        this.scheduleReply(() =>
          this.emit({
            type: "settings",
            subId: frame.subId,
            settings: this.remoteSettingsData,
            externalMcpInjectionEnabled: true,
          }),
        );
      } else {
        this.localSubId = frame.subId;
        this.scheduleReply(() =>
          this.emit({
            type: "settings",
            subId: frame.subId,
            settings: this.localSettings,
            externalMcpInjectionEnabled: true,
          }),
        );
      }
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
            error: {
              code: "unavailable",
              reason: "remote_unreachable",
              message: this.failRemoteWriteMessage ?? "Mac B refused",
              retryable: true,
            },
          }),
        );
        return;
      }
      const { type: _type, reqId, clientRequestId: _cid, machine: _m, ...patch } = frame;
      if (targetRemote) {
        this.remoteSettingsData = {
          ...this.remoteSettingsData,
          ...(patch as Partial<HostSettings>),
          ...(patch.storageCleanup
            ? {
                storageCleanup: {
                  ...this.remoteSettingsData.storageCleanup,
                  ...(patch.storageCleanup as Partial<HostSettings["storageCleanup"]>),
                },
              }
            : {}),
        };
      } else {
        this.localSettings = {
          ...this.localSettings,
          ...(patch as Partial<HostSettings>),
          ...(patch.storageCleanup
            ? {
                storageCleanup: {
                  ...this.localSettings.storageCleanup,
                  ...(patch.storageCleanup as Partial<HostSettings["storageCleanup"]>),
                },
              }
            : {}),
        };
      }
      const subId = targetRemote ? this.remoteSubId : this.localSubId;
      const nextSettings = targetRemote ? this.remoteSettingsData : this.localSettings;
      this.scheduleReply(() => {
        if (subId) {
          this.emit({
            type: "settings",
            subId,
            settings: nextSettings,
            externalMcpInjectionEnabled: true,
          });
        }
        this.emit({ type: "command_result", reqId, ok: true, value: {} });
      });
      return;
    }
    if (frame.type === "forge_providers") {
      this.scheduleReply(() =>
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { forgeProviders: [] },
        }),
      );
      return;
    }
    if (frame.type === "subscribe_storage_cleanup" || frame.type === "subscribe_memory") {
      this.scheduleReply(() =>
        this.emit({
          type: "error",
          subId: frame.subId,
          code: "not_available",
          message: "Not available in test",
        }),
      );
      return;
    }
    if (frame.type === "rescan_global_skills") {
      this.scheduleReply(() =>
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { globalSkills: { globalSkillsDir: "/tmp/skills", skills: [] } },
        }),
      );
    }
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameListeners.add(cb);
    return () => {
      this.frameListeners.delete(cb);
    };
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => {
      this.stateListeners.delete(cb);
    };
  }
  close(): void {
    this.state = "closed";
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameListeners]) cb(frame);
  }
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
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }) as MediaQueryList,
  });
  globalThis.ResizeObserver = StubResizeObserver;
  document.body.innerHTML = "";
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: originalMatchMedia,
  });
  globalThis.ResizeObserver = originalResizeObserver;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});
async function waitForUi<T>(fn: () => T, timeout = 5000): Promise<T> {
  return vi.waitFor(
    async () => {
      await act(async () => {
        await Promise.resolve();
      });
      return fn();
    },
    { timeout, interval: 10 },
  );
}
async function waitForSettledTransport(
  transport: MultiMachineSettingsTransport,
  requiredTypes: ReadonlyArray<ClientFrame["type"]>,
): Promise<void> {
  await waitForUi(() => {
    for (const type of requiredTypes) {
      expect(transport.sent.some((f) => f.type === type)).toBe(true);
    }
    expect(transport.pendingReplies).toBe(0);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

function hostContextValue(client: HostClient) {
  return {
    client,
    now: () => new Date("2026-12-04T00:00:00.000Z"),
    desktop: false,
    build: null,
  };
}

function mountScopedPage(opts: {
  pathname: string;
  initialScopeMachine?: string | null;
  transportOpts?: ConstructorParameters<typeof MultiMachineSettingsTransport>[0];
  children: ReactNode;
}) {
  const transport = new MultiMachineSettingsTransport(opts.transportOpts);
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });

  function Harness() {
    const [selected, setSelected] = useState<string | null>(opts.initialScopeMachine ?? null);
    return (
      <V1I18n>
        <HostProvider value={hostContextValue(client)}>
          <SettingsScopeProvider
            pathname={opts.pathname}
            selectedMachineId={selected}
            onSelectMachine={setSelected}
          >
            <Suspense fallback={null}>{opts.children}</Suspense>
          </SettingsScopeProvider>
        </HostProvider>
      </V1I18n>
    );
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(<Harness />);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    container.remove();
  });
  return { container, transport, client };
}

describe("Settings machine scope across all host-backed pages", () => {
  it("hides SettingsScopeSentence on device-only pages (Appearance, Shortcuts, SnapShots, Voice) and older hosts", async () => {
    for (const pathname of [
      "/settings/appearance",
      "/settings/keybindings",
      "/settings/snap-shot",
      "/settings/voice",
    ]) {
      const { container, transport } = mountScopedPage({
        pathname,
        children: <SettingsScopeSentence />,
      });
      await waitForSettledTransport(transport, ["subscribe_host_status", "subscribe_fleet"]);
      expect(container.querySelector("[data-settings-scope-sentence]"), pathname).toBeNull();
    }
    const older = mountScopedPage({
      pathname: "/settings/general",
      transportOpts: { remoteSettingsCap: false },
      children: <SettingsScopeSentence />,
    });
    await waitForSettledTransport(older.transport, ["subscribe_host_status", "subscribe_fleet"]);
    expect(older.container.querySelector("[data-settings-scope-sentence]")).toBeNull();
  });

  it("General: switching to Mac B loads Mac B values and writes strictly to Mac B; All environments fans out and toasts partial failure", async () => {
    const toasts: Array<{ type: string; title: string; description?: string }> = [];
    registerSettingsScopeToast((type, title, description) => {
      toasts.push({ type, title, ...(description ? { description } : {}) });
    });
    const { container, transport } = mountScopedPage({
      pathname: "/settings/general",
      transportOpts: {
        localSettings: { keepAwakeWhileAgentsWork: true },
        remoteSettingsData: { keepAwakeWhileAgentsWork: false },
        failRemoteWriteMessage: "Mac B is offline",
      },
      children: (
        <V1Boundary>
          <GeneralSettingsScreen />
        </V1Boundary>
      ),
    });
    // Default with 2 machines is "All environments".
    const keepAwakeSwitch = await waitForUi(() => {
      const sentence = container.querySelector("[data-settings-scope-sentence]");
      expect(sentence?.textContent).toContain("Applying settings across");
      expect(sentence?.textContent).toContain("All environments");
      const sw = container.querySelector<HTMLButtonElement>(
        '#keep-awake-while-agents-work [role="switch"]',
      );
      expect(sw).not.toBeNull();
      expect(sw?.hasAttribute("data-disabled")).toBe(false);
      return sw;
    });
    // Toggle "Keep awake while agents work" under "All environments": fans out to Mac A + Mac B and fires GOAT 1 partial failure toast.
    act(() => {
      keepAwakeSwitch?.click();
    });
    await waitForUi(() => {
      const fanOutFrames = transport.sent.filter((f) => f.type === "update_settings");
      expect(fanOutFrames).toHaveLength(2);
      expect(fanOutFrames.some((f) => f.machine === undefined)).toBe(true);
      expect(fanOutFrames.some((f) => f.machine?.nodeId === MAC_B.nodeId)).toBe(true);
      expect(toasts.at(-1)).toMatchObject({
        type: "error",
        title: "Setting saved on some environments",
      });
      expect(toasts.at(-1)?.description).toContain("Could not save on Mac B: Mac B is offline");
      expect(toasts.at(-1)?.description).toContain("Saved on Mac A.");
    });
    // Switch scope to Mac B only: reads Mac B's value (false) without touching Mac A.
    const trigger = container.querySelector<HTMLButtonElement>("[data-settings-scope-trigger]");
    act(() => {
      trigger?.click();
    });
    const macBOption = await waitForUi(() => {
      const opt = container.querySelector<HTMLButtonElement>(
        `[data-settings-scope-option="${MAC_B.nodeId}"]`,
      );
      expect(opt).not.toBeNull();
      return opt;
    });
    act(() => {
      macBOption?.click();
    });
    await waitForUi(() => {
      expect(container.querySelector("[data-settings-scope-sentence]")?.textContent).toContain(
        "Applying settings on",
      );
      expect(
        container
          .querySelector<HTMLButtonElement>('#keep-awake-while-agents-work [role="switch"]')
          ?.getAttribute("aria-checked"),
      ).toBe("false");
    });
  });

  it("disables watch policy writes to an older remote host", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/source-control", initialScopeMachine: MAC_B.nodeId,
      transportOpts: { remoteSettingsData: {} }, children: <SourceControlSettingsMain />,
    });
    const select = await waitForUi(() => {
      const el = container.querySelector<HTMLSelectElement>('select[aria-label="Failed checks"]');
      expect(el).not.toBeNull();
      expect(el?.disabled).toBe(true);
      expect(container.querySelector('[data-watch-policy]')?.textContent).toContain("Update this host");
      return el;
    });
    act(() => { if (select) { select.value = "ignore"; select.dispatchEvent(new Event("change", { bubbles: true })); } });
    expect(transport.sent.filter((f) => f.type === "update_settings")).toHaveLength(0);
  });

  it("enables watch policy writes only for a supporting target", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/source-control", initialScopeMachine: MAC_B.nodeId,
      transportOpts: { remoteSettingsData: { pullRequestWatchPolicySupported: true } }, children: <SourceControlSettingsMain />,
    });
    const select = await waitForUi(() => {
      const el = container.querySelector<HTMLSelectElement>('select[aria-label="Failed checks"]');
      expect(el?.disabled).toBe(false);
      return el;
    });
    act(() => { if (select) { select.value = "ignore"; select.dispatchEvent(new Event("change", { bubbles: true })); } });
    await waitForUi(() => expect(transport.sent.filter((f) => f.type === "update_settings")).toEqual([
      expect.objectContaining({ machine: MAC_B, pullRequestWatchPolicy: expect.objectContaining({ checksFailed: "ignore" }) }),
    ]));
  });

  it("Source Control: switching to Mac B hides local forge discovery and toggles worktree default on Mac B only", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/source-control",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: {
        localSettings: { newWorktreesStartFromOrigin: true },
        remoteSettingsData: { newWorktreesStartFromOrigin: false },
      },
      children: <SourceControlSettingsMain />,
    });
    const toggle = await waitForUi(() => {
      expect(container.querySelector("[data-forge-providers-remote-only]")).not.toBeNull();
      const sw = container.querySelector<HTMLButtonElement>('button[role="switch"]');
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    act(() => {
      toggle?.click();
    });
    await waitForUi(() => {
      const writes = transport.sent.filter((f) => f.type === "update_settings");
      expect(writes).toHaveLength(1);
      expect(writes[0]).toMatchObject({
        type: "update_settings",
        newWorktreesStartFromOrigin: true,
        machine: MAC_B,
      });
    });
  });

  it("Computer use: switching to Mac B edits computerUseEnabled & cursor settings on Mac B and hides local macOS permissions", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/computer-use",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: {
        localSettings: { computerUseEnabled: true, showAgentCursor: true },
        remoteSettingsData: { computerUseEnabled: false, showAgentCursor: false },
      },
      children: <ComputerUseSettingsMain />,
    });
    const masterSwitch = await waitForUi(() => {
      expect(container.querySelector("[data-cua-remote-only]")).not.toBeNull();
      expect(container.querySelector("[data-cua-helper-card]")).toBeNull();
      const sw = container.querySelector<HTMLButtonElement>(
        'button[role="switch"][aria-label="Enable Computer Use"]',
      );
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    act(() => {
      masterSwitch?.click();
    });
    await waitForUi(() => {
      expect(
        transport.sent.some(
          (f) =>
            f.type === "update_settings" &&
            f.computerUseEnabled === true &&
            f.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
    });
  });

  it("Storage: switching to Mac B edits worktree retention rules on Mac B and shows Mac B's free space and cleanup", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/storage",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: {
        localSettings: {
          storageCleanup: { ...DEFAULT_HOST_SETTINGS.storageCleanup, worktreeOnMerge: true },
        },
        remoteSettingsData: {
          storageCleanup: { ...DEFAULT_HOST_SETTINGS.storageCleanup, worktreeOnMerge: false },
        },
      },
      children: (
        <V1Boundary>
          <StorageSettingsScreen />
        </V1Boundary>
      ),
    });
    const mergeSwitch = await waitForUi(() => {
      // Mac B's free space and cleanup (its own feed; this host predates remoteStorage, so it says why).
      expect(container.querySelector("[data-disk-usage-remote]")).not.toBeNull();
      expect(container.querySelector("[data-cleanup-remote]")?.textContent).toContain("Mac B");
      const sw = container.querySelector<HTMLElement>(
        '[role="switch"][aria-label="Delete merged worktrees"]',
      );
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    act(() => {
      mergeSwitch?.click();
    });
    await waitForUi(() => {
      expect(
        transport.sent.some(
          (f) =>
            f.type === "update_settings" &&
            f.storageCleanup?.worktreeOnMerge === true &&
            f.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
    });
  });

  it("Skills & MCP: switching to Mac B edits agent tools settings on Mac B and shows remote-only notices for local MCP/skills folders", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/integrations",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: {
        localSettings: { enableAgentThemeWrites: false },
        remoteSettingsData: { enableAgentThemeWrites: true },
      },
      children: (
        <V1Boundary>
          <SkillsMcpSettingsScreen />
        </V1Boundary>
      ),
    });
    // SkillsMcpSettingsScreen is React.lazy in surfaces.ts; wait for lazy mount + remote scope + live Mac B settings.
    const themeSwitch = await waitForUi(() => {
      expect(container.querySelector("[data-mcp-remote-only]")).not.toBeNull();
      expect(container.querySelector("[data-global-skills-remote-only]")).not.toBeNull();
      const sw = container.querySelector<HTMLButtonElement>('#agent-tools [role="switch"]');
      expect(sw?.getAttribute("aria-checked")).toBe("true");
      return sw;
    });
    act(() => {
      themeSwitch?.click();
    });
    await waitForUi(() => {
      expect(
        transport.sent.some(
          (f) =>
            f.type === "update_settings" &&
            f.enableAgentThemeWrites === false &&
            f.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
    });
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
      await waitForUi(() => {
        expect(sourceControl.container.querySelector("[data-forge-providers-remote-only]")?.textContent).toBe(
          "Git CLI 감지는 Mac B에서 직접 해요. 아래 워크트리 기본값은 Mac B에 적용돼요.",
        );
      });
    } finally {
      setWebLocaleForTest(null);
    }
  });

  it("Memory: switching to Mac B edits all remote HostSettings memory toggles on Mac B only", async () => {
    const { container, transport } = mountScopedPage({
      pathname: "/settings/memory",
      initialScopeMachine: MAC_B.nodeId,
      transportOpts: {
        localSettings: { memoryEnabled: true, memorySyncEnabled: false },
        remoteSettingsData: { memoryEnabled: false, memorySyncEnabled: true },
      },
      children: <MemorySettingsMain />,
    });
    const memSwitch = await waitForUi(() => {
      expect(container.querySelector("[data-memory-remote-settings]")).not.toBeNull();
      expect(container.querySelector("[data-memory-remote-only]")).not.toBeNull();
      const sw = container.querySelector<HTMLButtonElement>(
        'button[role="switch"][aria-label="Use memory in conversations"]',
      );
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    act(() => {
      memSwitch?.click();
    });
    await waitForUi(() => {
      expect(
        transport.sent.some(
          (f) =>
            f.type === "update_settings" &&
            f.memoryEnabled === true &&
            f.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
    });
  });

  it("P1 regression: remote-only single-machine fleet and incomplete transitions fail closed and never write bare local update_settings", async () => {
    const sentCommands: Array<Record<string, unknown>> = [];
    const fakeClient = {
      command: async (body: Record<string, unknown>) => {
        sentCommands.push(body);
        return { type: "command_result" as const, reqId: "r1", ok: true as const, value: {} };
      },
    };
    const remoteOnlyMachines = [
      {
        nodeId: MAC_B.nodeId,
        name: MAC_B.name,
        ref: MAC_B,
        isLocal: false,
        online: true,
        state: "online" as const,
      },
    ];
    // 1. Remote-only single-machine fleet with Mac B selected: targets Mac B (NOT local) and keeps visible true.
    const singleRemote = resolveSettingsMachineScope({
      pathname: "/settings/general",
      selectedMachineId: MAC_B.nodeId,
      machines: remoteOnlyMachines,
      fleetLoaded: true,
      remoteSettingsSupported: true,
    });
    expect(singleRemote.visible).toBe(true);
    expect(singleRemote.scope).toMatchObject({
      kind: "environment",
      isLocal: false,
      remoteMachine: MAC_B,
    });
    const ctxSingleRemote: SettingsMachineScopeContextValue = {
      pathname: "/settings/general",
      ...singleRemote,
      remoteSettingsSupported: true,
      machines: remoteOnlyMachines,
      selectedMachineId: MAC_B.nodeId,
      selectMachine: () => {},
    };
    await saveScopedHostSettings(
      fakeClient as unknown as Pick<HostClient, "command">,
      ctxSingleRemote,
      { newWorktreesStartFromOrigin: false },
    );
    expect(sentCommands).toHaveLength(1);
    expect(sentCommands[0]).toMatchObject({
      type: "update_settings",
      machine: MAC_B,
      newWorktreesStartFromOrigin: false,
    });
    // 2. Pending capability or fleet load with explicit remote selection: resolves to loading and fails closed (0 commands sent).
    sentCommands.length = 0;
    const pendingCap = resolveSettingsMachineScope({
      pathname: "/settings/general",
      selectedMachineId: MAC_B.nodeId,
      machines: [],
      fleetLoaded: false,
      remoteSettingsSupported: null,
    });
    expect(pendingCap.scope.kind).toBe("loading");
    const pendingOutcome = await saveScopedHostSettings(
      fakeClient as unknown as Pick<HostClient, "command">,
      {
        pathname: "/settings/general",
        ...pendingCap,
        remoteSettingsSupported: null,
        machines: [],
        selectedMachineId: MAC_B.nodeId,
        selectMachine: () => {},
      },
      { newWorktreesStartFromOrigin: false },
    );
    expect(pendingOutcome.ok).toBe(false);
    expect(sentCommands).toHaveLength(0);
    // 3. Older host (remoteSettingsSupported === false) with explicit remote selection: resolves to unavailable and fails closed.
    const olderHost = resolveSettingsMachineScope({
      pathname: "/settings/general",
      selectedMachineId: MAC_B.nodeId,
      machines: remoteOnlyMachines,
      fleetLoaded: true,
      remoteSettingsSupported: false,
    });
    expect(olderHost.scope.kind).toBe("unavailable");
    const olderOutcome = await saveScopedHostSettings(
      fakeClient as unknown as Pick<HostClient, "command">,
      {
        pathname: "/settings/general",
        ...olderHost,
        remoteSettingsSupported: false,
        machines: remoteOnlyMachines,
        selectedMachineId: MAC_B.nodeId,
        selectMachine: () => {},
      },
      { newWorktreesStartFromOrigin: false },
    );
    expect(olderOutcome.ok).toBe(false);
    expect(sentCommands).toHaveLength(0);
  });

  it("P1 regression: A save pending -> switch to B -> switch back to A -> new A save ignores late old A response", async () => {
    const deferredUpdates: Array<{ reqId: string; value: boolean; reply: (ok: boolean) => void }> = [];

    class DeferredUpdateTransport extends MultiMachineSettingsTransport {
      override send(frame: ClientFrame): void {
        if (frame.type === "update_settings") {
          this.sent.push(frame);
          const reqId = frame.reqId;
          const value = frame.keepAwakeWhileAgentsWork === true;
          deferredUpdates.push({
            reqId,
            value,
            reply: (ok: boolean) => {
              this.emit(
                ok
                  ? { type: "command_result", reqId, ok: true, value: {} }
                  : {
                      type: "command_result",
                      reqId,
                      ok: false,
                      error: {
                        code: "unavailable",
                        reason: "stale_failed",
                        message: "Stale A save failed",
                        retryable: true,
                      },
                    },
              );
            },
          });
          return;
        }
        super.send(frame);
      }
    }
    const transport = new DeferredUpdateTransport({
      localSettings: { keepAwakeWhileAgentsWork: true },
      remoteSettingsData: { keepAwakeWhileAgentsWork: false },
    });
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });

    let setScopeExternally: (next: string | null) => void = () => {};
    function Harness() {
      const [selected, setSelected] = useState<string | null>(MAC_A.nodeId);
      setScopeExternally = setSelected;
      return (
        <V1I18n>
          <HostProvider value={hostContextValue(client)}>
            <SettingsScopeProvider
              pathname="/settings/general"
              selectedMachineId={selected}
              onSelectMachine={setSelected}
            >
              <V1Boundary>
                <GeneralSettingsScreen />
              </V1Boundary>
            </SettingsScopeProvider>
          </HostProvider>
        </V1I18n>
      );
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(<Harness />);
    });
    cleanups.push(() => {
      act(() => root.unmount());
      client.close();
      container.remove();
    });

    // 1. Start save #1 on Mac A (toggle true -> false); leave it pending.
    const sw = () =>
      container.querySelector<HTMLButtonElement>('#keep-awake-while-agents-work [role="switch"]');
    await waitForUi(() => {
      expect(sw()?.getAttribute("aria-checked")).toBe("true");
      expect(sw()?.hasAttribute("data-disabled")).toBe(false);
    });
    act(() => {
      sw()?.click();
    });
    await waitForUi(() => {
      expect(deferredUpdates).toHaveLength(1);
    });
    const staleSaveA = deferredUpdates[0];

    // 2. Switch to Mac B, then back to Mac A.
    act(() => {
      setScopeExternally(MAC_B.nodeId);
    });
    await waitForUi(() => {
      expect(sw()?.getAttribute("aria-checked")).toBe("false");
    });

    act(() => {
      setScopeExternally(MAC_A.nodeId);
    });
    await waitForUi(() => {
      expect(sw()?.getAttribute("aria-checked")).toBe("true");
    });

    // 3. Start save #2 on Mac A and resolve it first (ok: true).
    act(() => {
      sw()?.click();
    });
    await waitForUi(() => {
      expect(deferredUpdates).toHaveLength(2);
    });
    const newerSaveA = deferredUpdates[1];
    act(() => {
      newerSaveA?.reply(true);
    });
    await waitForUi(() => {
      expect(sw()?.getAttribute("aria-checked")).toBe("false");
    });

    // 4. Now resolve the stale save #1 late with an error: must NOT overwrite UI or set stale error!
    act(() => {
      staleSaveA?.reply(false);
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(sw()?.getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).not.toContain("Stale A save failed");
  });

  it("P1 regression: remote-only All environments fleet on Memory targets listed remotes only and never writes to local host", async () => {
    const macC: MachineRef = { nodeId: "node-mac-c", name: "Mac C" };
    const remoteOnlyFleet: FleetSnapshot = {
      machines: [
        { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-04T00:00:00.000Z" }, cached: false },
        { status: { machine: macC, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-04T00:00:00.000Z" }, cached: false },
      ],
    };
    class RemoteOnlyFleetTransport extends MultiMachineSettingsTransport {
      override send(frame: ClientFrame): void {
        if (frame.type === "subscribe_fleet") {
          this.sent.push(frame);
          this.scheduleReply(() => this.emit({ type: "fleet", subId: frame.subId, snapshot: remoteOnlyFleet }));
          return;
        }
        if (frame.type === "update_settings" && frame.machine?.nodeId === macC.nodeId) {
          this.sent.push(frame);
          this.scheduleReply(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} }));
          return;
        }
        super.send(frame);
      }
    }
    const transport = new RemoteOnlyFleetTransport({
      localSettings: { memoryEnabled: true },
      remoteSettingsData: { memoryEnabled: false },
    });
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    await waitForSettledTransport(transport, ["subscribe_host_status"]);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <V1I18n>
          <HostProvider value={hostContextValue(client)}>
            <SettingsScopeProvider pathname="/settings/memory" selectedMachineId={null} onSelectMachine={() => {}}>
              <MemorySettingsMain />
            </SettingsScopeProvider>
          </HostProvider>
        </V1I18n>,
      );
    });
    cleanups.push(() => { act(() => root.unmount()); client.close(); container.remove(); });

    // Renders MemoryRemoteScopeView reading representative remote settings (Mac B: false), never local subscribe_memory.
    const memSwitch = await waitForUi(() => {
      expect(container.querySelector("[data-memory-remote-settings]")).not.toBeNull();
      const sw = container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Use memory in conversations"]');
      expect(sw?.getAttribute("aria-checked")).toBe("false");
      return sw;
    });
    expect(transport.sent.filter((f) => f.type === "subscribe_memory")).toHaveLength(0);
    act(() => { memSwitch?.click(); });

    await waitForUi(() => {
      const writes = transport.sent.filter((f) => f.type === "update_settings");
      expect(writes).toHaveLength(2);
      expect(writes.every((f) => f.machine !== undefined)).toBe(true);
      expect(writes.map((f) => f.machine?.nodeId).sort()).toEqual([MAC_B.nodeId, macC.nodeId].sort());
    });
  });
});
