// @vitest-environment jsdom
// Screen-level tests for Settings > Providers machine scope switching (P1 machine-scoped settings).
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  FleetSnapshot,
  HostFrame,
  MachineRef,
  ServerProviderEntry,
} from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { SettingsScopeProvider } from "../settings/settingsScope.tsx";
import { ProvidersProvider } from "./context.tsx";
import { hostProviderPort } from "./hostProviderPort.ts";
import { ProvidersContent } from "./ProvidersMode.tsx";
import { openProviders, providersSearch, setProvidersOpener, type ProvidersTarget } from "./navigation.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const MAC_OFFLINE: MachineRef = { nodeId: "node-mac-off", name: "Mac Offline" };
const DEVICE_URL = "https://auth.example.invalid/device";

const FLEET_THREE_MACHINES: FleetSnapshot = {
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
    {
      status: {
        machine: MAC_OFFLINE,
        state: "offline",
        path: "relayed",
        directRoute: null,
        lastSeenAt: "2026-12-04T00:00:00.000Z",
      },
      cached: true,
    },
  ],
};

class MultiMachineProviderTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();
  private localProviders: ServerProviderEntry[];
  private remoteProviders: ServerProviderEntry[];
  private remoteSettings: boolean;
  private remoteProviderFlows: boolean;
  private fleet: FleetSnapshot;
  private localProvidersSubId: string | null = null;
  private remoteProvidersSubId: string | null = null;
  private fleetSubId: string | null = null;

  constructor(opts: {
    localProviders: ServerProviderEntry[];
    remoteProviders: ServerProviderEntry[];
    remoteSettings: boolean;
    remoteProviderFlows?: boolean;
    fleet: FleetSnapshot;
  }) {
    this.localProviders = opts.localProviders;
    this.remoteProviders = opts.remoteProviders;
    this.remoteSettings = opts.remoteSettings;
    this.remoteProviderFlows = opts.remoteProviderFlows ?? false;
    this.fleet = opts.fleet;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_host_status") {
      queueMicrotask(() =>
        this.emit({
          type: "host_status",
          subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: this.remoteSettings,
          ...(this.remoteProviderFlows ? { remoteProviderFlows: true, remoteProviderSetup: true } : {}),
        } as unknown as HostFrame),
      );
      return;
    }
    if (frame.type === "subscribe_fleet_summary") {
      queueMicrotask(() =>
        this.emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame),
      );
      return;
    }
    if (frame.type === "subscribe_fleet") {
      this.fleetSubId = frame.subId;
      queueMicrotask(() =>
        this.emit({ type: "fleet", subId: frame.subId, snapshot: this.fleet }),
      );
      return;
    }
    if (frame.type === "subscribe_providers") {
      const targetMachine = frame.machine;
      if (targetMachine && targetMachine.nodeId === MAC_B.nodeId) {
        this.remoteProvidersSubId = frame.subId;
        queueMicrotask(() =>
          this.emit({
            type: "providers",
            subId: frame.subId,
            providers: this.remoteProviders,
          }),
        );
      } else {
        this.localProvidersSubId = frame.subId;
        queueMicrotask(() =>
          this.emit({
            type: "providers",
            subId: frame.subId,
            providers: this.localProviders,
          }),
        );
      }
      return;
    }
    if (frame.type === "subscribe_settings" && frame.machine?.nodeId === MAC_B.nodeId) {
      queueMicrotask(() => this.emit({ type: "settings", subId: frame.subId, settings: { ...DEFAULT_HOST_SETTINGS, providerOrder: [] } } as unknown as HostFrame));
      return;
    }
    if (frame.type === "update_settings") {
      queueMicrotask(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} }));
      return;
    }
    if (frame.type === "set_provider_instance") {
      const targetRemote = frame.machine?.nodeId === MAC_B.nodeId;
      const list = targetRemote ? this.remoteProviders : this.localProviders;
      const updated = list.map((entry) =>
        entry.instanceId === frame.instanceId
          ? {
              ...entry,
              enabled: frame.enabled,
              ...(frame.displayName !== undefined ? { displayName: frame.displayName } : {}),
            }
          : entry,
      );
      if (targetRemote) this.remoteProviders = updated;
      else this.localProviders = updated;
      const subId = targetRemote ? this.remoteProvidersSubId : this.localProvidersSubId;
      queueMicrotask(() => {
        if (subId) {
          this.emit({ type: "providers", subId, providers: updated });
        }
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      });
      return;
    }
    if (frame.type === "refresh_providers") {
      const targetRemote = frame.machine?.nodeId === MAC_B.nodeId;
      const list = targetRemote ? this.remoteProviders : this.localProviders;
      const subId = targetRemote ? this.remoteProvidersSubId : this.localProvidersSubId;
      queueMicrotask(() => {
        if (subId) {
          this.emit({ type: "providers", subId, providers: list });
        }
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      });
    }
    if (frame.type === "provider_auth_start" && frame.machine?.nodeId === MAC_B.nodeId) {
      // Mac B runs the sign-in; its provider feed shows the device code to the person at home.
      const authState = {
        instanceId: frame.instanceId, phase: "waiting", flowId: "flow-b-1", authorizationUrl: DEVICE_URL,
        expiresAt: null, message: null,
        interaction: { type: "deviceCode", id: "device-1", url: DEVICE_URL, userCode: "WXYZ-1234" },
      } as const;
      this.updateRemote(frame.instanceId, (entry) => ({ ...entry, authFlow: authState as unknown as NonNullable<ServerProviderEntry["authFlow"]> }));
      queueMicrotask(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { authState } } as unknown as HostFrame));
      return;
    }
    if (frame.type === "provider_install_start" && frame.machine?.nodeId === MAC_B.nodeId) {
      // Mac B installs the provider, then reports it installed and not signed in yet.
      const installState = {
        driver: "codex", operationId: "op-b-1", phase: "succeeded", downloadedBytes: 0, totalBytes: null,
        version: "0.169.0", installedVersion: "0.169.0", canRemove: false, message: null,
      } as const;
      this.updateRemote(frame.instanceId, (entry) => ({
        ...entry,
        install: installState as unknown as NonNullable<ServerProviderEntry["install"]>,
        probe: { ...entry.probe, installed: true, status: "warning", version: "0.169.0", auth: { status: "unauthenticated" } },
      }));
      queueMicrotask(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { installState } } as unknown as HostFrame));
    }
  }

  private updateRemote(instanceId: string, change: (entry: ServerProviderEntry) => ServerProviderEntry): void {
    this.remoteProviders = this.remoteProviders.map((entry) => (entry.instanceId === instanceId ? change(entry) : entry));
    const subId = this.remoteProvidersSubId;
    const providers = this.remoteProviders;
    queueMicrotask(() => { if (subId) this.emit({ type: "providers", subId, providers }); });
  }

  pushFleet(next: FleetSnapshot): void {
    this.fleet = next;
    if (this.fleetSubId) {
      this.emit({ type: "fleet", subId: this.fleetSubId, snapshot: next });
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
    for (const cb of [...this.stateListeners]) cb("closed");
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameListeners]) cb(frame);
  }
}

const cleanups: Array<() => void> = [];

beforeEach(() => {
  document.body.innerHTML = "";
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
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

function makeProviders(suffix: string): ServerProviderEntry[] {
  const base = demoProviderEntries("2026-12-04T00:00:00.000Z").slice(0, 2);
  return base.map((entry) => ({
    ...entry,
    displayName: `${entry.displayName ?? entry.instanceId} (${suffix})`,
  }));
}

function mountProviders(opts: {
  remoteSettings: boolean;
  remoteProviderFlows?: boolean;
  remoteProviders?: ServerProviderEntry[];
  fleet?: FleetSnapshot;
  initialScopeMachine?: string;
  initialSearch?: Record<string, string>;
}) {
  const localProviders = makeProviders("Local A");
  const remoteProviders = opts.remoteProviders ?? makeProviders("Remote B");
  const transport = new MultiMachineProviderTransport({
    localProviders,
    remoteProviders,
    remoteSettings: opts.remoteSettings,
    remoteProviderFlows: opts.remoteProviderFlows ?? false,
    fleet: opts.fleet ?? FLEET_THREE_MACHINES,
  });
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  const localPort = hostProviderPort(client);

  function Harness() {
    const [ui, setUiState] = useState<UiState>(() => ({
      ...DEFAULT_UI,
      mode: "settings",
      settingsPath: "/settings/providers",
      settingsSearch: opts.initialSearch ? opts.initialSearch : opts.initialScopeMachine ? { scopeMachine: opts.initialScopeMachine } : {},
    }));
    const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
      setUiState((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }));
    };
    const onSelectMachine = (nodeId: string | null) => {
      setUi((prev) => {
        const nextSearch: Record<string, string> = { ...(prev.settingsSearch ?? {}) };
        if (nodeId) nextSearch.scopeMachine = nodeId;
        else delete nextSearch.scopeMachine;
        return { settingsSearch: nextSearch };
      });
    };
    return (
      <HostProvider
        value={{
          client,
          now: () => new Date("2026-12-04T00:00:00.000Z"),
          desktop: false,
          build: null,
        }}
      >
        <ProvidersProvider port={localPort}>
          <SettingsScopeProvider
            pathname="/settings/providers"
            selectedMachineId={ui.settingsSearch?.scopeMachine ?? null}
            onSelectMachine={onSelectMachine}
          >
            <ProvidersContent ui={ui} setUi={setUi} />
          </SettingsScopeProvider>
        </ProvidersProvider>
      </HostProvider>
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
    localPort.dispose();
    client.close();
    container.remove();
  });
  return { container, transport, client };
}

describe("Settings > Providers opened from a model picker", () => {
  const claude = () => demoProviderEntries("2026-12-04T00:00:00.000Z").filter((e) => e.instanceId === "codex" || e.instanceId === "claudeAgent");
  /** What Workspace does with the picker's target, from a Settings that last showed another machine. */
  const jump = (target: ProvidersTarget) => {
    let search: Record<string, string> = {};
    setProvidersOpener((wanted) => { search = providersSearch({ scopeMachine: MAC_OFFLINE.nodeId }, wanted); });
    openProviders(target);
    setProvidersOpener(null);
    return search;
  };

  it("shows the provider on that machine and focuses its Sign in once its list arrives", async () => {
    const scrolled = vi.fn();
    HTMLElement.prototype.scrollIntoView = scrolled;
    const { container, transport } = mountProviders({
      remoteSettings: true, remoteProviderFlows: true, remoteProviders: claude(),
      initialSearch: jump({ scopeMachine: MAC_B.nodeId, instanceId: "claudeAgent" }),
    });
    await waitForUi(() => {
      expect(container.querySelector('[data-provider-detail="claudeAgent"]')).not.toBeNull();
      expect(document.activeElement?.textContent).toBe("Sign in");
    });
    expect(container.querySelector('[data-provider-row="claudeAgent"]')?.getAttribute("aria-current")).toBe("page");
    expect(scrolled.mock.contexts).toContain(container.querySelector('[data-provider-row="claudeAgent"]'));
    expect(transport.sent.some((frame) => frame.type === "provider_auth_start")).toBe(false);
    // The request is used up: picking another provider leaves focus with the person.
    const row = container.querySelector<HTMLButtonElement>('[data-provider-row="codex"]')!;
    act(() => { row.focus(); row.click(); });
    await waitForUi(() => expect(container.querySelector('[data-provider-detail="codex"]')).not.toBeNull());
    expect(document.activeElement).toBe(row);
  });

  it("marks the provider's row for a second account opened on that machine", async () => {
    const { container } = mountProviders({ remoteSettings: true, initialSearch: { scopeMachine: MAC_B.nodeId, instanceId: "codex-2" } });
    await waitForUi(() => expect(container.querySelector('[data-provider-detail="codex-2"]')).not.toBeNull());
    expect(container.querySelector("h1")?.textContent).toContain("Remote B");
    expect([...container.querySelectorAll("[data-provider-row]")].map((r) => [r.getAttribute("data-provider-row"), r.getAttribute("aria-current")])).toEqual([["codex", "page"]]);
  });

  it("saves a provider's move, with all its accounts, on that machine only", async () => {
    const { container, transport } = mountProviders({ remoteSettings: true, remoteProviders: demoProviderEntries("2026-12-04T00:00:00.000Z").slice(0, 3), initialSearch: { scopeMachine: MAC_B.nodeId } });
    const grip = await waitForUi(() => { const g = container.querySelector('[data-provider-grip="codex"]'); if (!g) throw new Error("no grip"); return g; });
    act(() => { grip.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true })); });
    await waitForUi(() => expect(transport.sent.filter((frame) => frame.type === "update_settings")).toEqual([
      expect.objectContaining({ machine: MAC_B, providerOrder: ["claudeAgent", "codex", "codex-2"] }),
    ]));
  });

  it("does not move focus when the page was not opened from a picker", async () => {
    const { container } = mountProviders({ remoteSettings: true, remoteProviders: claude(), initialSearch: { scopeMachine: MAC_B.nodeId, instanceId: "claudeAgent" } });
    await waitForUi(() => expect(container.querySelector('[data-provider-detail="claudeAgent"]')).not.toBeNull());
    expect(document.activeElement).toBe(document.body);
  });
});

describe("Settings > Providers machine scope", () => {
  it("hides the scope picker when connected to an older host without remoteSettings", async () => {
    const { container } = mountProviders({ remoteSettings: false });
    await waitForUi(() => {
      expect(container.textContent).toContain("Local A");
    });
    expect(container.querySelector("[data-settings-scope-sentence]")).toBeNull();
  });

  it("switches to Mac B, loads Mac B providers, routes refresh and edits strictly to Mac B, and omits All environments", async () => {
    const { container, transport } = mountProviders({ remoteSettings: true });
    await waitForUi(() => {
      const scopeBar = container.querySelector("[data-settings-scope-sentence]");
      expect(scopeBar).not.toBeNull();
      expect(scopeBar?.textContent).toContain("Applying settings on");
      expect(scopeBar?.textContent).toContain("Mac A");
      expect(container.textContent).toContain("Local A");
    });

    // Open menu: Providers is single-environment-only so "All environments" is NOT offered.
    const trigger = container.querySelector<HTMLButtonElement>("[data-settings-scope-trigger]");
    expect(trigger).not.toBeNull();
    act(() => {
      trigger?.click();
    });
    const macBOption = await waitForUi(() => {
      expect(container.querySelector('[data-settings-scope-option="all"]')).toBeNull();
      expect(container.textContent).toContain("Mac Offline");
      expect(container.textContent).toContain("Offline");
      const opt = container.querySelector<HTMLButtonElement>(
        `[data-settings-scope-option="${MAC_B.nodeId}"]`,
      );
      expect(opt).not.toBeNull();
      return opt;
    });

    // Select Mac B.
    act(() => {
      macBOption?.click();
    });
    const refreshBtn = await waitForUi(() => {
      expect(container.textContent).toContain("Remote B");
      expect(container.textContent).not.toContain("Local A");
      expect(
        transport.sent.some(
          (frame) => frame.type === "subscribe_providers" && frame.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
      const btn = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Check all providers again"]',
      );
      expect(btn).not.toBeNull();
      return btn;
    });

    // Click "Check all providers again": routes refresh_providers to Mac B only.
    act(() => {
      refreshBtn?.click();
    });
    await waitForUi(() => {
      expect(
        transport.sent.some(
          (frame) => frame.type === "refresh_providers" && frame.machine?.nodeId === MAC_B.nodeId,
        ),
      ).toBe(true);
    });

    // Toggle the selected provider off on Mac B: set_provider_instance names Mac B only.
    const enabledToggle = container.querySelector<HTMLButtonElement>('button[role="switch"]');
    expect(enabledToggle).not.toBeNull();
    act(() => {
      enabledToggle?.click();
    });
    await waitForUi(() => {
      const setFrames = transport.sent.filter((frame) => frame.type === "set_provider_instance");
      expect(setFrames).toHaveLength(1);
      expect(setFrames[0]).toMatchObject({
        type: "set_provider_instance",
        machine: MAC_B,
        enabled: false,
      });
    });
  });

  it("shows GOAT 1 offline copy when an offline machine is selected and removed copy when a machine leaves the fleet", async () => {
    const { container, transport } = mountProviders({
      remoteSettings: true,
      initialScopeMachine: MAC_OFFLINE.nodeId,
    });
    await waitForUi(() => {
      expect(container.textContent).toContain("Reconnect Mac Offline to set up its providers.");
    });

    // Remove the selected machine from the fleet snapshot.
    act(() => {
      transport.pushFleet({
        machines: FLEET_THREE_MACHINES.machines.filter(
          (m) => m.status.machine.nodeId !== MAC_OFFLINE.nodeId,
        ),
      });
    });
    await waitForUi(() => {
      expect(container.textContent).toContain("This environment is no longer available.");
    });
  });
});

/** Mac B's providers as Mac A's window sees them: the first one signed out (or not installed), able to sign in and install. */
function remoteSignedOut(installed: boolean): ServerProviderEntry[] {
  return makeProviders("Remote B").map((entry, index) => index === 0 ? {
    ...entry,
    setup: { canAuthenticate: true, canInstall: true },
    probe: installed
      ? { ...entry.probe, status: "warning", auth: { status: "unauthenticated" } }
      : { ...entry.probe, installed: false, status: "error", version: null, auth: { status: "unknown" } },
  } as ServerProviderEntry : entry);
}

// Each flow waits through up to three waitForUi steps (5 s each) plus the protected secret's real
// 500 ms arming delay. The test timeout sits above that sum so a slow step fails with the
// expectation it waited on, not a bare 5 s TestTimeoutError (ci:full 48662363407).
describe("Settings > Providers on another machine: sign-in and install run there", { timeout: 20_000 }, () => {
  it("signs in to Mac B's provider from this window: the step goes to Mac B and its device code and link show here", async () => {
    const opened: string[] = [];
    vi.spyOn(window, "open").mockImplementation(((url?: string | URL) => { opened.push(String(url)); return null; }) as typeof window.open);
    const { container, transport } = mountProviders({
      remoteSettings: true, remoteProviderFlows: true, remoteProviders: remoteSignedOut(true), initialScopeMachine: MAC_B.nodeId,
    });
    const signIn = await waitForUi(() => {
      expect(container.textContent).toContain("Remote B");
      const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Sign in");
      expect(button).toBeTruthy();
      return button!;
    });
    act(() => { signIn.click(); });
    await waitForUi(() => {
      const starts = transport.sent.filter((frame) => frame.type === "provider_auth_start");
      expect(starts).toHaveLength(1);
      expect(starts[0]).toMatchObject({ type: "provider_auth_start", machine: MAC_B });
      expect(container.querySelector("[data-protected-secret]")).not.toBeNull();
    });
    // Device code is masked by default behind the 4-layer protected secret guard.
    expect(container.textContent).not.toContain("WXYZ-1234");
    const showBtn = await waitForUi(() => {
      const btn = container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]');
      expect(btn).not.toBeNull();
      expect(btn?.disabled).toBe(false);
      return btn!;
    });
    act(() => { showBtn.click(); });
    expect(container.textContent).toContain("WXYZ-1234");
    expect(container.textContent).not.toContain("Open GOAT on");
    expect(opened).toContain(DEVICE_URL);
  });

  it("installs a provider missing on Mac B from this window, then goes straight on to sign in there", async () => {
    vi.spyOn(window, "open").mockImplementation((() => null) as typeof window.open);
    const { container, transport } = mountProviders({
      remoteSettings: true, remoteProviderFlows: true, remoteProviders: remoteSignedOut(false), initialScopeMachine: MAC_B.nodeId,
    });
    const install = await waitForUi(() => {
      const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Install");
      expect(button).toBeTruthy();
      return button!;
    });
    act(() => { install.click(); });
    await waitForUi(() => {
      expect(transport.sent.find((frame) => frame.type === "provider_install_start")).toMatchObject({ machine: MAC_B });
      expect(transport.sent.find((frame) => frame.type === "provider_auth_start")).toMatchObject({ machine: MAC_B });
      expect(container.querySelector("[data-protected-secret]")).not.toBeNull();
    });
    expect(container.textContent).not.toContain("WXYZ-1234");
    const showBtn = await waitForUi(() => {
      const btn = container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]');
      expect(btn).not.toBeNull();
      expect(btn?.disabled).toBe(false);
      return btn!;
    });
    act(() => { showBtn.click(); });
    expect(container.textContent).toContain("WXYZ-1234");
    expect(container.textContent).not.toContain("Open GOAT on");
  });

  it("says this machine needs an update when its host cannot run provider steps on another machine", async () => {
    const { container, transport } = mountProviders({
      remoteSettings: true, remoteProviderFlows: false, remoteProviders: remoteSignedOut(true), initialScopeMachine: MAC_B.nodeId,
    });
    const signIn = await waitForUi(() => {
      const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Sign in");
      expect(button).toBeTruthy();
      return button!;
    });
    act(() => { signIn.click(); });
    await waitForUi(() => {
      expect(container.textContent).toContain("Update GOAT 2 on this machine to install or sign in to providers on Mac B from here.");
    });
    expect(transport.sent.some((frame) => frame.type === "provider_auth_start")).toBe(false);
  });
});
