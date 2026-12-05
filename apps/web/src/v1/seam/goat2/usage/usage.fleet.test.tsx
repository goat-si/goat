// @vitest-environment jsdom
// Lane goat2_p6_fleet_usage: the Usage page fleet view (split from usage.test.tsx to keep it under 1,000 lines).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachineUsage, ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import { __setClientSettingsForTests } from "../../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import { readUsagePagePreferences, saveUsagePagePreferences } from "../../../components/usage/usagePagePreferences.ts";
import { V1UsageScreen } from "./V1UsageScreen.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const CHECKED_AT = "2026-11-30T11:55:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makeProvider(
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry {
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", label: `${driver} Pro`, email: `${driver}@example.com` },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}


let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

function mountScreen(props: Parameters<typeof V1UsageScreen>[0]) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  return {
    host,
    async render(nextProps: Parameters<typeof V1UsageScreen>[0] = props) {
      await act(async () => {
        root.render(
          <V1I18n>
            <V1UsageScreen {...nextProps} />
          </V1I18n>,
        );
      });
    },
  };
}

beforeEach(() => {
  localStorage.clear();
  disposeSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  unmount?.();
  unmount = null;
  disposeSettings?.[Symbol.dispose]();
  disposeSettings = null;
  vi.restoreAllMocks();
  localStorage.clear();
});


describe("V1UsageScreen fleet limits (lane goat2_p6_fleet_usage)", () => {
  const KEY = "acct1_209ea5a025a585fb35f58fc2277231cf";
  const machineUsage = (
    nodeId: string,
    name: string,
    usage: Partial<FleetMachineUsage["providers"][number]["usage"]>,
    extra: Partial<FleetMachineUsage> = {},
  ): FleetMachineUsage => ({
    machine: { nodeId, name },
    state: "online",
    lastSeenAt: CHECKED_AT,
    providers: [
      {
        instanceId: "codex",
        driver: "codex",
        usage: {
          providerInstanceId: "codex",
          checkedAt: CHECKED_AT,
          windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 40, resetsAt: "2026-12-06T12:00:00.000Z" }],
          ...usage,
        },
      },
    ],
    ...extra,
  });

  it("shows one account used on two machines once, a second account and an unknown account apart", async () => {
    const screen = mountScreen({
      entries: [makeProvider("codex", "codex")],
      providersRefused: null,
      cards: {},
      fleetMachines: [
        machineUsage("a", "Mac Studio", { accountKey: KEY, accountLabel: "d•••@example.com" }, { lastSeenAt: undefined }),
        machineUsage("b", "cc-04", { accountKey: KEY, accountLabel: "d•••@example.com", checkedAt: "2026-11-30T11:20:00.000Z" }),
        machineUsage("c", "cc-15", { accountKey: "acct1_00112233445566778899aabbccddeeff", accountLabel: "o•••@example.com" }),
        machineUsage("d", "lidge", {}),
      ],
      localNodeId: "a",
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const rows = [...screen.host.querySelectorAll("[data-usage-fleet-row]")];
    expect(rows).toHaveLength(3);
    const shared = screen.host.querySelector(`[data-usage-fleet-row="${KEY}"]`)!;
    expect(shared.textContent).toContain("d•••@example.com");
    expect([...shared.querySelectorAll("[data-usage-fleet-machine]")].map((m) => m.getAttribute("data-usage-fleet-machine"))).toEqual(["a", "b"]);
    expect(shared.textContent).toContain("Mac Studio (this machine)");
    expect(shared.textContent).toContain("Used on 2 machines");
    const unknown = rows.find((r) => r.getAttribute("data-usage-fleet-row")?.startsWith("unknown:"))!;
    expect(unknown.textContent).toContain("Account unknown · lidge");
    // The per-instance sections give way to the fleet rows.
    expect(screen.host.querySelector("[data-usage-provider-section]")).toBeNull();
  });

  it("greys an old reading with its age and machine instead of hiding it", async () => {
    const screen = mountScreen({
      entries: [],
      providersRefused: null,
      cards: {},
      fleetMachines: [
        machineUsage("b", "cc-04", { accountKey: KEY, accountLabel: "d•••@example.com", checkedAt: "2026-11-30T11:20:00.000Z" }, { state: "offline" }),
      ],
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const row = screen.host.querySelector(`[data-usage-fleet-row="${KEY}"]`)!;
    expect(row.hasAttribute("data-stale")).toBe(true);
    expect(row.textContent).toContain("Stale");
    const window = row.querySelector('[data-usage-fleet-window="weekly"]')!;
    expect(window.hasAttribute("data-stale")).toBe(true);
    expect(window.textContent).toContain("As of 40 min ago · cc-04");
    expect(row.textContent).toContain("offline");
  });
  it("ages readings while open: one fresh at mount is greyed five minutes later without a new frame", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
    try {
      vi.setSystemTime(NOW);
      const screen = mountScreen({
        entries: [],
        providersRefused: null,
        cards: {},
        fleetMachines: [machineUsage("b", "cc-04", { accountKey: KEY, accountLabel: "d•••@example.com", checkedAt: new Date(NOW).toISOString() })],
        onRefreshProviders: async () => {},
        onOpenThread: () => {},
      });
      await screen.render();
      const row = () => screen.host.querySelector(`[data-usage-fleet-row="${KEY}"]`)!;
      expect(row().hasAttribute("data-stale")).toBe(false);
      await act(async () => {
        vi.advanceTimersByTime(6 * 60_000);
      });
      expect(row().hasAttribute("data-stale")).toBe(true);
      expect(row().textContent).toContain("As of 6 min ago");
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers a filter for a provider only another machine reports, and a reset when it is hidden", async () => {
    saveUsagePagePreferences({ ...readUsagePagePreferences(), metric: "limits", hiddenProviders: ["grok"] });
    const grokOnly: FleetMachineUsage = {
      ...machineUsage("b", "cc-04", { accountKey: KEY, accountLabel: "d•••@example.com" }),
      providers: [{ instanceId: "grok", driver: "grok", usage: { providerInstanceId: "grok", checkedAt: CHECKED_AT, windows: [{ id: "daily", kind: "other", label: "Daily", usedPercent: 10 }] } }],
    };
    const screen = mountScreen({
      entries: [],
      providersRefused: null,
      cards: {},
      fleetMachines: [grokOnly],
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    expect(screen.host.textContent).toContain("All providers are currently filtered out.");
    const reset = [...screen.host.querySelectorAll("button")].find((b) => b.textContent === "Reset filters")!;
    await act(async () => reset.click());
    expect(screen.host.querySelector('[data-usage-fleet-section="grok"]')).not.toBeNull();
  });
});

