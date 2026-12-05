// @vitest-environment jsdom
import { EnvironmentId } from "@goat/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  lastModalProps: null as Record<string, unknown> | null,
}));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Modal: (props: { visible?: boolean; children?: ReactNode; [key: string]: unknown }) => {
    if (props.visible) {
      mocks.lastModalProps = props;
      return <div data-testid="modal">{props.children}</div>;
    }
    return null;
  },
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: {
    children?: ReactNode;
    contentContainerStyle?: { readonly alignItems?: string };
  }) => <div data-row-align={props.contentContainerStyle?.alignItems}>{props.children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      aria-selected={props.accessibilityState?.selected}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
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
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 20, left: 0 }),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ count: 0, refs: [] }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  AppTextInput: (props: {
    testID?: string;
    value?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      data-testid={props.testID}
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: { label: string }) => <span>{props.label}</span>,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: vi.fn(),
}));
vi.mock("../workspace/ListFilterMenu", () => ({
  ListFilterMenu: (props: { label: string }) => (
    <div data-testid="compact-list-filter-menu">{props.label}</div>
  ),
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [] }),
}));
vi.mock("../../state/preferences", () => ({
  updateMobilePreferencesAtom: Symbol("updateMobilePreferencesAtom"),
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: Symbol("summary") },
  environmentThreadShells: {},
}));

import { PROJECT_PICKER_SHEET_THRESHOLD, ThreadListFilters } from "./ThreadListFilters";
import { useHomeListOptions } from "./home-list-options";
import { resetFleetUiState, selectFleetMachine } from "../fleet/fleetModel";
import { remoteMachineKey } from "../fleet/threadMachine";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("ThreadListFilters project picker scaling", () => {
  beforeEach(() => {
    resetFleetUiState();
    mocks.navigate.mockReset();
    mocks.lastModalProps = null;
  });

  it("shares the thread machine filter with other tabs", () => {
    const mac = EnvironmentId.make("env-mac");
    const linux = EnvironmentId.make("env-linux");
    function ThreadSelection() {
      const { options, setSelectedEnvironmentId } = useHomeListOptions(new Set([mac, linux]));
      return (
        <button onClick={() => setSelectedEnvironmentId(linux)}>
          {options.selectedEnvironmentId ?? "all"}
        </button>
      );
    }
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => root.render(<ThreadSelection />));
    act(() => selectFleetMachine(mac));
    expect(host.textContent).toBe("env-mac");
    act(() => host.querySelector("button")?.click());
    expect(host.textContent).toBe("env-linux");
    const remote = remoteMachineKey(mac, "peer-1");
    act(() => selectFleetMachine(remote));
    expect(host.textContent).toBe(remote);
    act(() => selectFleetMachine(null));
    expect(host.textContent).toBe("all");
    act(() => root.unmount());
  });

  it("keeps compact ListFilterMenu when project count is within threshold", () => {
    const projects = Array.from({ length: PROJECT_PICKER_SHEET_THRESHOLD }, (_, i) => ({
      key: `proj-${i + 1}`,
      label: `Project ${i + 1}`,
    }));
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <ThreadListFilters
          gutter={16}
          environments={[{ environmentId: EnvironmentId.make("env-1"), label: "Mac Studio" }]}
          projects={projects}
          selectedEnvironmentId={null}
          selectedProjectKey={null}
          onEnvironmentChange={vi.fn()}
          onProjectChange={vi.fn()}
        />,
      );
    });

    expect(host.querySelector('[data-testid="compact-list-filter-menu"]')).not.toBeNull();
    expect(
      host.querySelector('[data-testid="thread-filters-machine-pill"]')?.textContent,
    ).toContain("All machines");
    expect(host.querySelector('[data-testid="thread-filters-project-picker-trigger"]')).toBeNull();

    act(() => root.unmount());
  });

  it("opens a searchable virtualized LegendList formSheet when projects exceed threshold", () => {
    const onProjectChange = vi.fn();
    const projects = Array.from({ length: PROJECT_PICKER_SHEET_THRESHOLD + 6 }, (_, i) => ({
      key: `proj-${i + 1}`,
      label: i === 11 ? "Mobile Runtime" : `Project ${i + 1}`,
    }));

    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <ThreadListFilters
          gutter={16}
          environments={[{ environmentId: EnvironmentId.make("env-1"), label: "Mac Studio" }]}
          projects={projects}
          selectedEnvironmentId={null}
          selectedProjectKey={null}
          onEnvironmentChange={vi.fn()}
          onProjectChange={onProjectChange}
        />,
      );
    });

    const trigger = host.querySelector(
      '[data-testid="thread-filters-project-picker-trigger"]',
    ) as HTMLButtonElement | null;
    expect(trigger).not.toBeNull();
    expect(host.querySelector('[data-testid="compact-list-filter-menu"]')).toBeNull();

    act(() => {
      trigger?.click();
    });

    expect(host.querySelector('[data-testid="project-picker-sheet"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="legend-list"]')).not.toBeNull();
    expect(mocks.lastModalProps?.presentationStyle).toBe("formSheet");
    expect(mocks.lastModalProps?.allowSwipeDismissal).toBe(true);

    // Filter projects via search input
    const input = host.querySelector(
      '[data-testid="project-picker-search-input"]',
    ) as HTMLInputElement;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "mobile");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    expect(host.querySelector('[data-testid="project-picker-option-proj-12"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="project-picker-option-proj-1"]')).toBeNull();

    // Select matching project
    const option = host.querySelector(
      '[data-testid="project-picker-option-proj-12"]',
    ) as HTMLButtonElement;
    act(() => {
      option.click();
    });

    expect(onProjectChange).toHaveBeenCalledWith("proj-12");
    expect(host.querySelector('[data-testid="project-picker-sheet"]')).toBeNull();

    act(() => root.unmount());
  });
});

describe("ThreadListFilters row alignment", () => {
  beforeEach(() => resetFleetUiState());

  it("centres the machine chip, the project chip and the clear button on one line", () => {
    // MachinePill and the clear button are 44pt targets; a ListFilterMenu chip is shorter, so a
    // top-aligned row put the selected machine chip about 7pt below the project chip (owner report).
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <ThreadListFilters
          gutter={16}
          environments={[{ environmentId: EnvironmentId.make("env-1"), label: "mac-studio" }]}
          projects={[{ key: "proj-1", label: "goat2" }]}
          selectedEnvironmentId={EnvironmentId.make("env-1")}
          selectedProjectKey={null}
          onEnvironmentChange={vi.fn()}
          onProjectChange={vi.fn()}
        />,
      );
    });
    const pill = host.querySelector('[data-testid="thread-filters-machine-pill"]');
    const menu = host.querySelector('[data-testid="compact-list-filter-menu"]');
    const clear = host.querySelector('[aria-label="Reset thread filters"]');
    const row = pill?.closest("[data-row-align]");
    expect(row).not.toBeNull();
    expect(row?.contains(menu)).toBe(true);
    expect(row?.contains(clear)).toBe(true);
    expect(row?.getAttribute("data-row-align")).toBe("center");
    act(() => root.unmount());
  });
});
