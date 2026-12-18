// @vitest-environment jsdom
import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { Profiler, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const modalPropsSpy = vi.hoisted(() => ({
  latest: null as Record<string, unknown> | null,
  platform: "ios" as "ios" | "android",
}));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: {
    label: string;
    leadingContent?: ReactNode;
    selected?: boolean;
    glass?: boolean;
    trailingIcon?: string;
    maxFontSizeMultiplier?: number;
  }) => (
    <span
      data-chip-glass={String(props.glass)}
      data-chip-selected={String(props.selected)}
      data-font-scale={props.maxFontSizeMultiplier}
    >
      {props.leadingContent}
      {props.label}
      <span data-symbol={props.trailingIcon} />
    </span>
  ),
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return modalPropsSpy.platform;
    },
  },
  KeyboardAvoidingView: (props: { children?: ReactNode; behavior?: string }) => (
    <div data-testid="keyboard-avoiding-view" data-behavior={props.behavior}>
      {props.children}
    </div>
  ),
  Modal: (props: { visible?: boolean; children?: ReactNode; [key: string]: unknown }) => {
    if (props.visible) {
      modalPropsSpy.latest = props;
      return <div data-testid="modal">{props.children}</div>;
    }
    return null;
  },
  View: (props: { children?: ReactNode; testID?: string; className?: string }) => (
    <div data-testid={props.testID} className={props.className}>
      {props.children}
    </div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    className?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      className={props.className}
      aria-label={props.accessibilityLabel}
      aria-selected={props.accessibilityState?.selected}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 20, left: 0 }),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: <T,>(props: {
    data: ReadonlyArray<T>;
    keyExtractor: (item: T) => string;
    renderItem: (info: { item: T; index: number }) => ReactNode;
  }) => (
    <div data-testid="legend-list">
      {props.data.map((item, index) => (
        <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
      ))}
    </div>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; tabular?: boolean }) => (
    <span data-tabular={props.tabular ? "true" : undefined}>{props.children}</span>
  ),
  AppTextInput: (props: {
    testID?: string;
    accessibilityLabel?: string;
    value?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));

import {
  buildFleetMachineSummaries,
  buildFleetSwitcherListItems,
  compareFleetMachines,
  FLEET_UI_STORAGE_KEY,
  getFleetUiState,
  hydrateFleetUiStateFromStore,
  MAX_PINNED_MACHINES,
  MAX_RECENT_MACHINES,
  resetFleetUiState,
  selectFleetMachine,
  togglePinFleetMachine,
  type FleetMachineSummary,
} from "./fleetModel";
import { FleetSwitcherSheet, statusDotClassName, statusLabel } from "./FleetSwitcherSheet";
import { MachinePill } from "./MachinePill";
import { createMemoryKvBackend, defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  focusedMachineIdAtom,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
} from "../../state/steadyShells";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeThirtyMachines(): ReadonlyArray<FleetMachineSummary> {
  const machines: FleetMachineSummary[] = [];
  for (let index = 1; index <= 30; index += 1) {
    const id = EnvironmentId.make(`machine-${String(index).padStart(2, "0")}`);
    const status =
      index === 30 ? "error" : index >= 25 ? "offline" : index >= 22 ? "sleeping" : "online";
    const waitingCount = index === 12 ? 3 : index === 5 ? 1 : 0;
    const runningCount = status === "online" && index <= 10 ? 2 : 0;
    machines.push({
      environmentId: id,
      label: `Host ${String(index).padStart(2, "0")}`,
      status,
      waitingCount,
      runningCount,
    });
  }
  return machines;
}

describe("fleetModel 30-machine sorting and caps", () => {
  beforeEach(() => {
    resetFleetUiState();
  });

  it("sorts Needs you -> Online -> Sleeping/Offline -> Error", () => {
    const machines = makeThirtyMachines();
    const sorted = [...machines].sort(compareFleetMachines);
    // Needs you come first, sorted by waitingCount desc
    expect(sorted[0]?.label).toBe("Host 12");
    expect(sorted[1]?.label).toBe("Host 05");
    // Error comes last
    expect(sorted.at(-1)?.label).toBe("Host 30");
    expect(sorted.at(-1)?.status).toBe("error");
  });

  it("says a machine switched Off here is switched off, with a muted dot (#4778)", () => {
    const machine: FleetMachineSummary = {
      environmentId: EnvironmentId.make("laptop"),
      label: "Laptop",
      status: "switched_off",
      waitingCount: 0,
      runningCount: 0,
    };
    expect(statusLabel(machine.status, (source: string) => source)).toBe("Switched off");
    expect(statusDotClassName(machine)).toBe("bg-icon-muted");
  });

  it("caps pinned and recent sections to <= 5 entries each", () => {
    const machines = makeThirtyMachines();
    for (let i = 1; i <= 8; i += 1) {
      togglePinFleetMachine(EnvironmentId.make(`machine-${String(i).padStart(2, "0")}`));
      selectFleetMachine(EnvironmentId.make(`machine-${String(i + 10).padStart(2, "0")}`));
    }
    const state = getFleetUiState();
    expect(state.pinnedIds.length).toBeLessThanOrEqual(MAX_PINNED_MACHINES);
    expect(state.recentIds.length).toBeLessThanOrEqual(MAX_RECENT_MACHINES);

    const items = buildFleetSwitcherListItems(machines, {
      query: "",
      filter: "all",
      pinnedIds: state.pinnedIds,
      recentIds: state.recentIds,
    });
    const pinnedRows = items.filter((item) => item.kind === "machine" && item.section === "pinned");
    const recentRows = items.filter((item) => item.kind === "machine" && item.section === "recent");
    expect(pinnedRows.length).toBe(5);
    expect(recentRows.length).toBe(5);
  });

  it("persists pins, recents, and selected machine to hot-shell KV and syncs steadyShells across restarts", () => {
    const mac = EnvironmentId.make("machine-mac");
    const linux = EnvironmentId.make("machine-linux");
    const mini = EnvironmentId.make("machine-mini");

    togglePinFleetMachine(mac);
    togglePinFleetMachine(linux);
    selectFleetMachine(mac);
    selectFleetMachine(mini);

    // Persisted under goat.fleet.ui.v1
    const raw = defaultHotShellKvStore.getStringSync(FLEET_UI_STORAGE_KEY);
    expect(raw).not.toBeNull();
    expect(JSON.parse(raw ?? "{}")).toEqual({
      selectedEnvironmentId: mini,
      pinnedIds: [linux, mac],
      recentIds: [mini, mac],
    });

    // Synchronized into steadyShells atoms
    expect(appAtomRegistry.get(focusedMachineIdAtom)).toBe(mini);
    expect(appAtomRegistry.get(pinnedMachineIdsAtom)).toEqual([linux, mac]);
    expect(appAtomRegistry.get(recentMachineIdsAtom)).toEqual([mini, mac]);

    // Simulate cold restart: clear in-memory state + atoms, then re-hydrate from the persisted KV snapshot
    resetFleetUiState();
    expect(getFleetUiState().pinnedIds).toEqual([]);
    expect(appAtomRegistry.get(pinnedMachineIdsAtom)).toEqual([]);

    const restartKv = createMemoryKvBackend();
    restartKv.setStringSync(FLEET_UI_STORAGE_KEY, raw ?? "");
    const restored = hydrateFleetUiStateFromStore(restartKv);
    expect(restored.selectedEnvironmentId).toBe(mini);
    expect(restored.pinnedIds).toEqual([linux, mac]);
    expect(restored.recentIds).toEqual([mini, mac]);
    expect(appAtomRegistry.get(focusedMachineIdAtom)).toBe(mini);
    expect(appAtomRegistry.get(pinnedMachineIdsAtom)).toEqual([linux, mac]);
    expect(appAtomRegistry.get(recentMachineIdsAtom)).toEqual([mini, mac]);

    // External recordMachineFocus in steadyShells propagates back into fleetModel & persists
    recordMachineFocus(appAtomRegistry, linux);
    expect(getFleetUiState().recentIds[0]).toBe(linux);
  });

  it("computes real deduplicated waitingCount and runningCount in buildFleetMachineSummaries", () => {
    const mac = EnvironmentId.make("machine-mac");
    const linux = EnvironmentId.make("machine-linux");
    const summaries = buildFleetMachineSummaries(
      [
        { environmentId: mac, label: "Mac Studio", connectionState: "connected", isEnabled: true },
        { environmentId: linux, label: "Linux Box", connectionState: "connected", isEnabled: true },
      ],
      {
        inboxRefs: [{ environmentId: mac, threadId: "t-wait-1" }],
        threads: [
          // Duplicate of inbox ref -> must NOT double-count
          {
            environmentId: mac,
            id: "t-wait-1",
            archivedAt: null,
            deletedAt: null,
            hasPendingApprovals: true,
          },
          // Second waiting thread on mac
          {
            environmentId: mac,
            id: "t-wait-2",
            archivedAt: null,
            deletedAt: null,
            hasPendingUserInput: true,
          },
          // Running thread on mac
          {
            environmentId: mac,
            id: "t-run-1",
            archivedAt: null,
            deletedAt: null,
            runtime: {
              status: "running",
              activeRunId: null,
              activityStartedAt: null,
              providerInstanceId: ProviderInstanceId.make("prov-1"),
              providerName: null,
              lastError: null,
              updatedAt: "2026-12-01T15:00:00.000Z",
            },
          },
          // Running thread on linux
          {
            environmentId: linux,
            id: "t-run-2",
            archivedAt: null,
            deletedAt: null,
            runtime: {
              status: "running",
              activeRunId: null,
              activityStartedAt: null,
              providerInstanceId: ProviderInstanceId.make("prov-1"),
              providerName: null,
              lastError: null,
              updatedAt: "2026-12-01T15:00:00.000Z",
            },
          },
          // Archived thread must be ignored
          {
            environmentId: linux,
            id: "t-archived",
            archivedAt: "2026-12-01T12:00:00.000Z",
            deletedAt: null,
            hasPendingApprovals: true,
          },
        ],
      },
    );

    expect(summaries[0]).toMatchObject({
      environmentId: mac,
      waitingCount: 2,
      runningCount: 1,
    });
    expect(summaries[1]).toMatchObject({
      environmentId: linux,
      waitingCount: 0,
      runningCount: 1,
    });
  });
});

describe("MachinePill & FleetSwitcherSheet", () => {
  it("renders the machine filter chip with status, online counts and selection", () => {
    const onPress = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <MachinePill
          machineName="Mac Studio"
          onlineCount={21}
          totalCount={30}
          needsYouCount={2}
          onPress={onPress}
        />,
      );
    });

    expect(host.textContent).toContain("Mac Studio");
    expect(host.textContent).toContain("21/30");
    expect(host.querySelector('[data-testid="machine-status-dot"]')).not.toBeNull();
    expect(host.querySelector('[data-symbol="chevron.down"]')).not.toBeNull();
    expect(host.querySelector('[data-chip-glass="true"]')).not.toBeNull();
    expect(host.querySelector("[data-font-scale]")).not.toBeNull();

    const pill = host.querySelector('[data-testid="machine-pill"]') as HTMLButtonElement;
    act(() => {
      pill.click();
    });
    expect(onPress).toHaveBeenCalledOnce();

    act(() => root.unmount());
  });

  it("commits the sheet and chip before building matching machine rows", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    const commits: string[] = [];
    const record = () => {
      const chip = host.querySelector('[data-testid="fleet-filter-needs_you"]');
      const rows = host.querySelector('[data-testid="legend-list"]');
      if (chip) commits.push([chip.getAttribute("aria-selected"), Boolean(rows)].join("/"));
    };
    try {
      act(() => root.render(
        <Profiler id="switcher" onRender={record}>
          <FleetSwitcherSheet open machines={makeThirtyMachines()} pinnedIds={[]} recentIds={[]}
            selectedEnvironmentId={null} onClose={vi.fn()} onTogglePin={vi.fn()}
            onSelectMachine={vi.fn()} onPairMachine={vi.fn()} />
        </Profiler>,
      ));
      expect(commits[0]).toBe("false/false");
      expect(commits.at(-1)).toBe("false/true");
      commits.length = 0;
      act(() => host.querySelector<HTMLButtonElement>('[data-testid="fleet-filter-needs_you"]')!.click());
      expect(commits[0]).toBe("true/false");
      expect(commits.at(-1)).toBe("true/true");
    } finally {
      act(() => root.unmount());
    }
  });

  it.each([
    ["a machine", EnvironmentId.make("machine-01"), "fleet-machine-machine-01"],
    ["All machines", null, "fleet-option-all"],
  ])("marks the selected %s once, with the selected-row fill and no border or checkmark (PHIL-01)", (_name, selectedId, testId) => {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <FleetSwitcherSheet
          open
          machines={makeThirtyMachines()}
          selectedEnvironmentId={selectedId}
          pinnedIds={[]}
          recentIds={[]}
          allowAllOption
          onClose={vi.fn()}
          onSelectMachine={vi.fn()}
          onPairMachine={vi.fn()}
        />,
      );
    });
    const rows = host.querySelectorAll<HTMLButtonElement>(`[data-testid="${testId}"]`);
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) {
      expect(row.getAttribute("aria-selected")).toBe("true");
      // The app's selected-row fill (thread list, model picker, file tree): visible on the sheet in light and dark.
      expect(row.className).toContain("bg-thread-selected");
      expect(row.className.split(/\s+/)).not.toContain("border");
      expect(row.className).not.toMatch(/\bborder-(?:border|transparent)\b/);
      expect(row.querySelector('[data-symbol="checkmark"]')).toBeNull();
    }
    expect(host.querySelector('[data-symbol="checkmark"]')).toBeNull();
    act(() => root.unmount());
  });

  it("filters 30 machines by health chip & search and switches in 2 taps", () => {
    const machines = makeThirtyMachines();
    const onSelectMachine = vi.fn();
    const onClose = vi.fn();
    const onPairMachine = vi.fn();
    const onTogglePin = vi.fn();

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <FleetSwitcherSheet
          open
          machines={machines}
          selectedEnvironmentId={EnvironmentId.make("machine-01")}
          pinnedIds={[EnvironmentId.make("machine-01")]}
          recentIds={[EnvironmentId.make("machine-02")]}
          allowAllOption
          onClose={onClose}
          onSelectMachine={onSelectMachine}
          onTogglePin={onTogglePin}
          onPairMachine={onPairMachine}
        />,
      );
    });

    // Virtualized LegendList mounts inside an iOS formSheet Modal with all 30 machines + Pinned/Recent sections
    expect(modalPropsSpy.latest?.presentationStyle).toBe("formSheet");
    expect(modalPropsSpy.latest?.allowSwipeDismissal).toBe(true);
    expect(host.querySelector('[data-testid="legend-list"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="fleet-section-pinned"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="fleet-section-recent"]')).not.toBeNull();
    expect(host.textContent).toContain("21/30");

    // Tap "Needs you" health chip -> narrows to the 2 waiting machines
    const needsYouChip = host.querySelector(
      '[data-testid="fleet-filter-needs_you"]',
    ) as HTMLButtonElement;
    act(() => {
      needsYouChip.click();
    });
    expect(host.querySelector('[data-testid="fleet-machine-machine-12"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="fleet-machine-machine-05"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="fleet-machine-machine-01"]')).toBeNull();

    // Tap Host 12 -> selects and closes
    const host12 = host.querySelector(
      '[data-testid="fleet-machine-machine-12"]',
    ) as HTMLButtonElement;
    act(() => {
      host12.click();
    });
    expect(onSelectMachine).toHaveBeenCalledWith("machine-12");
    expect(onClose).toHaveBeenCalledOnce();

    // Tap + Pair machine CTA
    const pairButton = host.querySelector(
      '[data-testid="fleet-pair-machine-cta"]',
    ) as HTMLButtonElement;
    act(() => {
      pairButton.click();
    });
    expect(onPairMachine).toHaveBeenCalledOnce();

    act(() => root.unmount());
  });

  it("renders edge-to-edge translucent modal with backdrop dismiss and keyboard avoidance on Android", () => {
    modalPropsSpy.platform = "android";
    const onClose = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(
          <FleetSwitcherSheet
            open
            machines={makeThirtyMachines()}
            selectedEnvironmentId={null}
            pinnedIds={[]}
            recentIds={[]}
            allowAllOption
            onClose={onClose}
            onSelectMachine={vi.fn()}
            onPairMachine={vi.fn()}
          />,
        );
      });

      expect(modalPropsSpy.latest?.transparent).toBe(true);
      expect(modalPropsSpy.latest?.navigationBarTranslucent).toBe(true);
      expect(host.querySelector('[data-testid="keyboard-avoiding-view"]')).not.toBeNull();

      const backdrop = host.querySelector(
        '[data-testid="fleet-switcher-backdrop"]',
      ) as HTMLButtonElement | null;
      const sheet = host.querySelector('[data-testid="fleet-switcher-sheet"]') as HTMLDivElement | null;
      expect(backdrop).not.toBeNull();
      expect(backdrop?.className).toContain("absolute");
      expect(backdrop?.className).toContain("inset-0");
      expect(backdrop?.className).not.toContain("flex-1");
      expect(sheet?.className).toContain("h-[88%]");
      expect(sheet?.className).toContain("max-h-[88%]");
      expect(sheet?.className).not.toContain("flex-1");
      act(() => {
        backdrop?.click();
      });
      expect(onClose).toHaveBeenCalledOnce();
    } finally {
      modalPropsSpy.platform = "ios";
      act(() => root.unmount());
    }
  });
});
