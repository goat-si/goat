// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import {
  buildFleetAccountQuotaView,
  type FleetMachineProviderSource,
} from "./fleetAccountQuota.ts";
import {
  UsageScopeContext,
  type UsageScopeContextValue,
} from "./usageScopeContext.tsx";
import { fleetUsageReadingEntry } from "./usageSources.ts";
import { V1I18n } from "../i18n.tsx";
import { V1UsageScreen } from "./V1UsageScreen.tsx";
import { resetUsageLimitsRefreshForTests } from "./limitsRefresh.ts";
import { AUTO_SWITCH_ACCOUNT_OFF_MARKER, buildStatusBarUsageModel } from "./statusBarUsageModel.ts";
import { StatusBarUsagePopover } from "./StatusBarUsagePopover.tsx";
import { ThreadAutoResumeToggle } from "./ThreadAutoResumeToggle.tsx";
import { resetThreadAutoResumeStoreForTests } from "./threadAutoResumeStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-07T12:00:00.000Z");
const CHECKED_AT = "2026-12-07T11:58:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

function makeProvider(
  instanceId: string,
  driver: string,
  opts: {
    readonly email?: string;
    readonly accountKey?: string;
    readonly accountLabel?: string;
    readonly usedPercent?: number;
    readonly checkedAt?: string;
  } = {},
): ServerProviderEntry {
  const checkedAt = opts.checkedAt ?? CHECKED_AT;
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: {
        status: "authenticated",
        ...(opts.email ? { email: opts.email } : {}),
        label: "Pro",
      },
      models: [],
      checkedAt,
    },
    usage: {
      providerInstanceId: instanceId,
      checkedAt,
      ...(opts.accountKey ? { accountKey: opts.accountKey } : {}),
      ...(opts.accountLabel ? { accountLabel: opts.accountLabel } : {}),
      windows: [
        {
          id: driver === "antigravity" ? "gemini-5h" : "5h",
          kind: "session",
          label: "5h window",
          usedPercent: opts.usedPercent ?? 20,
          resetsAt: "2026-12-07T15:00:00.000Z",
        },
      ],
    },
  };
}

function mountScopedScreen(
  scopeValue: UsageScopeContextValue,
  entries: ReadonlyArray<ServerProviderEntry> | null,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => {
    root.render(
      <V1I18n>
        <UsageScopeContext.Provider value={scopeValue}>
          <V1UsageScreen
            entries={entries}
            providersRefused={null}
            cards={{}}
            onRefreshProviders={async () => {}}
            onOpenThread={() => {}}
            onOpenProviderSettings={() => {}}
            now={NOW}
          />
        </UsageScopeContext.Provider>
      </V1I18n>,
    );
  });
  return container;
}

beforeEach(() => {
  window.localStorage.clear();
  resetUsageLimitsRefreshForTests();
  disposeSettings = __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
});

afterEach(() => {
  unmount?.();
  unmount = null;
  disposeSettings?.[Symbol.dispose]();
  disposeSettings = null;
});

describe("AccountQuotaDistribution in V1UsageScreen", () => {
  it("renders deduplicated account cards across 20 machines, partial offline notice, expandable machine pills, and 1-click machine drill-down", () => {
    const sources: FleetMachineProviderSource[] = [];
    // Account A on 8 online machines (triggers +2 more expandable pill), Account B on 10 online machines, plus 2 offline machines.
    for (let i = 0; i < 8; i += 1) {
      sources.push({
        machine: { nodeId: `node-a-${i}`, name: i === 0 ? "jun's Mac" : `cc-a-${i}` },
        isLocal: i === 0,
        state: "online",
        lastSeenAt: i === 0 ? null : CHECKED_AT,
        feedStatus: "live",
        entries: [
          makeProvider("antigravity", "antigravity", {
            accountKey: "acct1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            accountLabel: "a•••@gmail.com",
            usedPercent: 25,
          }),
        ],
      });
    }
    for (let i = 0; i < 10; i += 1) {
      sources.push({
        machine: { nodeId: `node-b-${i}`, name: `cc-b-${i}` },
        isLocal: false,
        state: "online",
        lastSeenAt: CHECKED_AT,
        feedStatus: "live",
        entries: [
          makeProvider("antigravity", "antigravity", {
            accountKey: "acct1_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            accountLabel: "b•••@gmail.com",
            usedPercent: 60,
          }),
        ],
      });
    }
    for (let i = 0; i < 2; i += 1) {
      sources.push({
        machine: { nodeId: `node-off-${i}`, name: `cc-off-${i}` },
        isLocal: false,
        state: "offline",
        lastSeenAt: "2026-12-07T08:00:00.000Z",
        feedStatus: "offline",
        entries: null,
      });
    }

    const fleetView = buildFleetAccountQuotaView({ sources, now: NOW });
    const onSelectMachine = vi.fn();

    const container = mountScopedScreen(
      {
        hasSidebar: true,
        tab: "remaining",
        onTabChange: vi.fn(),
        selectedProvider: null,
        onSelectProvider: vi.fn(),
        selectedMachineId: null,
        onSelectMachine,
        fleetView,
        selectedMachine: null,
        selectedMachineEntries: sources[0]?.entries ?? [],
        selectedMachineRefused: null,
        selectedMachineIsRemote: false,
      },
      sources[0]?.entries ?? [],
    );

    // Partial fleet notice: 18 of 20 machines reported · 2 offline
    const partial = container.querySelector('[data-usage-fleet-partial=""]');
    expect(partial?.textContent).toContain("18 of 20 machines reported");
    expect(partial?.textContent).toContain("2 offline");

    // Provider summary: 2 accounts across 18 machines
    const summary = container.querySelector('[data-usage-fleet-provider-summary="antigravity"]');
    expect(summary?.textContent).toBe("2 accounts across 18 machines");

    // Exactly 2 deduplicated account cards (never 18)
    expect(container.querySelectorAll("[data-usage-account-card]")).toHaveLength(2);

    // Expandable "+2 more" pill works for Account A (8 machines -> 6 shown initially + "+2 more")
    const toggleA = container.querySelector<HTMLButtonElement>(
      '[data-usage-machines-toggle="antigravity:acct:acct1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]',
    );
    expect(toggleA?.textContent).toBe("+2 more");
    act(() => {
      toggleA?.click();
    });
    expect(toggleA?.textContent).toBe("Show fewer");

    // Clicking a machine pill scopes to that machine
    const pill = container.querySelector<HTMLButtonElement>('[data-usage-machine-pill="node-a-1"]');
    expect(pill?.textContent).toContain("cc-a-1");
    // Machines read as quiet text buttons inside the bordered account card: no bordered pill per machine.
    for (const control of [pill, toggleA]) {
      const classes = control?.className.split(/\s+/) ?? [];
      expect(classes).not.toContain("border");
      expect(classes.some((name) => name.startsWith("border-"))).toBe(false);
      expect(classes).toContain("hover:bg-(--surface-row-hover)");
    }
    act(() => {
      pill?.click();
    });
    expect(onSelectMachine).toHaveBeenCalledWith("node-a-1");
  });

  it("renders honest loading skeleton, offline machine state, and remote tokens notice with 1-click return to All machines", () => {
    // 1. Loading skeleton when all machines are loading
    const loadingView = buildFleetAccountQuotaView({
      sources: [
        {
          machine: { nodeId: "local", name: "MacBook Pro" },
          isLocal: true,
          state: "online",
          lastSeenAt: null,
          feedStatus: "loading",
          entries: null,
        },
      ],
      now: NOW,
    });
    const loadingHost = mountScopedScreen(
      {
        hasSidebar: true,
        tab: "remaining",
        onTabChange: vi.fn(),
        selectedProvider: null,
        onSelectProvider: vi.fn(),
        selectedMachineId: null,
        onSelectMachine: vi.fn(),
        fleetView: loadingView,
        selectedMachine: null,
        selectedMachineEntries: null,
        selectedMachineRefused: null,
        selectedMachineIsRemote: false,
      },
      null,
    );
    expect(loadingHost.querySelector('[data-usage-fleet-skeleton=""]')).not.toBeNull();
    (unmount as (() => void) | null)?.();
    unmount = null;

    // 2. Scoped to an offline machine -> honest offline state + 1-click All machines return
    const onSelectMachine = vi.fn();
    const offlineView = buildFleetAccountQuotaView({
      sources: [
        {
          machine: { nodeId: "cc-08", name: "cc-08" },
          isLocal: false,
          state: "offline",
          lastSeenAt: "2026-12-07T08:00:00.000Z",
          feedStatus: "offline",
          entries: null,
        },
      ],
      now: NOW,
    });
    const offlineMachine = offlineView.machines[0] ?? null;
    const offlineHost = mountScopedScreen(
      {
        hasSidebar: true,
        tab: "remaining",
        onTabChange: vi.fn(),
        selectedProvider: null,
        onSelectProvider: vi.fn(),
        selectedMachineId: "cc-08",
        onSelectMachine,
        fleetView: offlineView,
        selectedMachine: offlineMachine,
        selectedMachineEntries: null,
        selectedMachineRefused: null,
        selectedMachineIsRemote: true,
      },
      null,
    );
    expect(offlineHost.querySelector('[data-usage-machine-offline="cc-08"]')?.textContent).toContain(
      "cc-08 is offline",
    );
    act(() => {
      offlineHost.querySelector<HTMLButtonElement>('[data-usage-return-all-machines=""]')?.click();
    });
    expect(onSelectMachine).toHaveBeenCalledWith(null);
    (unmount as (() => void) | null)?.();
    unmount = null;

    // 3. Scoped to a remote machine in Tokens & cost tab -> honest local-host ledger notice
    const remoteTokensHost = mountScopedScreen(
      {
        hasSidebar: true,
        tab: "tokens",
        onTabChange: vi.fn(),
        selectedProvider: null,
        onSelectProvider: vi.fn(),
        selectedMachineId: "cc-08",
        onSelectMachine,
        fleetView: offlineView,
        selectedMachine: offlineMachine,
        selectedMachineEntries: null,
        selectedMachineRefused: null,
        selectedMachineIsRemote: true,
      },
      null,
    );
    expect(
      remoteTokensHost.querySelector('[data-usage-remote-tokens-notice="cc-08"]')?.textContent,
    ).toContain("cannot read other machines");
  });

  it("shows a selected offline machine's last fleet usage readings under its offline notice (P3-2)", () => {
    const cached = [
      fleetUsageReadingEntry({
        instanceId: "codex-studio",
        driver: "codex",
        displayName: "Codex",
        usage: {
          providerInstanceId: "codex-studio",
          checkedAt: "2026-12-07T10:00:00.000Z",
          accountKey: "acct1_" + "5".repeat(32),
          accountLabel: "s\u2022\u2022\u2022@example.com",
          windows: [{ id: "5h", kind: "session", label: "5h window", usedPercent: 18, resetsAt: "2026-12-07T14:00:00.000Z" }],
        },
      }),
    ];
    const view = buildFleetAccountQuotaView({
      sources: [
        {
          machine: { nodeId: "studio", name: "Mac Studio" },
          isLocal: false,
          state: "offline",
          lastSeenAt: "2026-12-07T10:05:00.000Z",
          feedStatus: "offline",
          entries: cached,
          entriesFrom: "fleetUsage",
        },
      ],
      now: NOW,
    });
    const host = mountScopedScreen(
      {
        hasSidebar: true,
        tab: "remaining",
        onTabChange: vi.fn(),
        selectedProvider: null,
        onSelectProvider: vi.fn(),
        selectedMachineId: "studio",
        onSelectMachine: vi.fn(),
        fleetView: view,
        selectedMachine: view.machines[0] ?? null,
        selectedMachineEntries: cached,
        selectedMachineRefused: null,
        selectedMachineIsRemote: true,
      },
      cached,
    );
    expect(host.querySelector('[data-usage-machine-offline="studio"]')?.textContent).toContain("Mac Studio is offline");
    expect(host.textContent).toContain("5h window");
    expect(host.textContent).toContain("82%");
  });

  it("renders every shown limit window of every saved account in StatusBarUsagePopover and toggles ThreadAutoResumeToggle", async () => {
    resetThreadAutoResumeStoreForTests();
    const entries: ServerProviderEntry[] = [
      { instanceId: "codex" as ServerProviderEntry["instanceId"], driver: "codex", displayName: "Personal", enabled: true, config: [AUTO_SWITCH_ACCOUNT_OFF_MARKER], capabilities: EMPTY_CAPS, probe: { installed: true, version: null, status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: CHECKED_AT }, usage: { providerInstanceId: "codex" as ServerProviderEntry["instanceId"], checkedAt: CHECKED_AT, windows: [{ id: "5h", label: "5-hour", kind: "session", usedPercent: 25 }, { id: "weekly", label: "Weekly", kind: "weekly", usedPercent: 40 }] } },
      { instanceId: "antigravity" as ServerProviderEntry["instanceId"], driver: "antigravity", displayName: "AG Main", enabled: true, config: [], capabilities: EMPTY_CAPS, probe: { installed: true, version: null, status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: CHECKED_AT }, usage: { providerInstanceId: "antigravity" as ServerProviderEntry["instanceId"], checkedAt: CHECKED_AT, windows: [{ id: "gemini-5h", label: "Gemini Models · 5-hour", kind: "session", usedPercent: 20 }, { id: "gemini-weekly", label: "Gemini Models · Weekly", kind: "weekly", usedPercent: 92 }, { id: "claude-weekly", label: "Claude Models · Weekly", kind: "weekly", usedPercent: 99 }] } },
      { instanceId: "claudeAgent" as ServerProviderEntry["instanceId"], driver: "claudeAgent", enabled: true, config: [], capabilities: EMPTY_CAPS, probe: { installed: true, version: null, status: "warning", message: "Checking status…", auth: { status: "unknown" }, models: [], checkedAt: CHECKED_AT } },
    ] as ServerProviderEntry[];
    const model = buildStatusBarUsageModel(entries, NOW);
    expect([model.totalAccounts, model.totalWindows, model.probingCount, model.tightestPercent]).toEqual([3, 4, 1, 8]);
    expect(model.groups[0]?.autoSwitchOptedOut).toBe(true);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => { root.render(<><StatusBarUsagePopover entries={entries} now={NOW} defaultOpen /><ThreadAutoResumeToggle threadId="thr-opt" resetAt="2026-12-07T14:00:00.000Z" now={NOW} /></>); });
    expect(document.querySelectorAll("[data-status-bar-usage-window]").length).toBe(4);
    const sw = host.querySelector<HTMLButtonElement>('[data-thread-auto-resume-toggle="thr-opt"]');
    expect(sw?.getAttribute("aria-checked")).toBe("false");
    await act(async () => { sw?.click(); });
    expect(sw?.getAttribute("aria-checked")).toBe("true");
    act(() => root.unmount());
    host.remove();
  });
});
