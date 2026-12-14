// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  lastModalProps: null as Record<string, unknown> | null,
  theme: "light" as "light" | "dark",
  platform: "ios" as "ios" | "android",
}));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
  KeyboardAvoidingView: (props: { children?: ReactNode; behavior?: string }) => (
    <div data-testid="keyboard-avoiding-view" data-behavior={props.behavior}>
      {props.children}
    </div>
  ),
  Modal: (props: { visible?: boolean; children?: ReactNode; [key: string]: unknown }) => {
    if (props.visible) {
      mocks.lastModalProps = props;
      return <div data-testid="modal">{props.children}</div>;
    }
    return null;
  },
  View: (props: { children?: ReactNode; testID?: string; className?: string }) => (
    <div data-testid={props.testID} className={props.className}>
      {props.children}
    </div>
  ),
  ScrollView: (props: {
    children?: ReactNode;
    horizontal?: boolean;
    contentContainerStyle?: { readonly alignItems?: string };
  }) => <div data-horizontal={props.horizontal} data-row-align={props.contentContainerStyle?.alignItems}>{props.children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    className?: string;
    hitSlop?: number;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      className={props.className}
      data-slop={props.hitSlop}
      role={props.accessibilityRole}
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
  AppText: (props: { children?: ReactNode; className?: string }) =>
    <span className={props.className}>{props.children}</span>,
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
vi.mock("expo-glass-effect", () => ({
  GlassView: (props: { children?: ReactNode; colorScheme?: string; tintColorClassName?: string }) => (
    <div data-theme={props.colorScheme} data-tint={props.tintColorClassName}>{props.children}</div>
  ),
}));
vi.mock("../../native/native-glass", () => ({
  get NATIVE_LIQUID_GLASS_SUPPORTED() {
    return mocks.platform === "ios";
  },
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: mocks.theme }),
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
import type { Project, ThreadCard } from "../../../../../packages/contracts-rs/src/index";
import {
  presentThreadShell,
  scopeProject,
  type EnvironmentProject,
  type EnvironmentThreadShell,
} from "@goat2/client-runtime/state/models";
import { isScratchProject } from "@goat2/client-runtime/state/projects";
import { projectShellSnapshot } from "../../../../../packages/client-runtime/src/goat2/shellProjection";
import { buildHomeProjectScopes, homeProjectFilterOptions } from "./homeThreadList";
import { labelProjectFilterOptions } from "./projectFilterLabels";
import { GOAT2_NO_PROJECT_ROOT } from "@goat2/client";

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

  it("supports edge-to-edge backdrop dismissal and keyboard avoidance on Android", () => {
    mocks.platform = "android";
    const projects = Array.from({ length: PROJECT_PICKER_SHEET_THRESHOLD + 2 }, (_, i) => ({
      key: `proj-${i + 1}`,
      label: `Project ${i + 1}`,
    }));
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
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

      const trigger = host.querySelector(
        '[data-testid="thread-filters-project-picker-trigger"]',
      ) as HTMLButtonElement;
      act(() => trigger.click());

      expect(mocks.lastModalProps?.navigationBarTranslucent).toBe(true);
      expect(host.querySelector('[data-testid="keyboard-avoiding-view"]')).not.toBeNull();

      const backdrop = host.querySelector(
        '[data-testid="project-picker-backdrop"]',
      ) as HTMLButtonElement | null;
      const sheet = host.querySelector('[data-testid="project-picker-sheet"]') as HTMLDivElement | null;
      expect(backdrop).not.toBeNull();
      expect(backdrop?.className).toContain("absolute");
      expect(backdrop?.className).toContain("inset-0");
      expect(backdrop?.className).not.toContain("flex-1");
      expect(sheet?.className).toContain("h-[85%]");
      expect(sheet?.className).toContain("max-h-[85%]");
      expect(sheet?.className).not.toContain("flex-1");
      act(() => backdrop?.click());
      expect(host.querySelector('[data-testid="project-picker-sheet"]')).toBeNull();
    } finally {
      mocks.platform = "ios";
      act(() => root.unmount());
    }
  });
});

describe("ThreadListFilters row alignment", () => {
  beforeEach(() => resetFleetUiState());

  it.each([["ios", "light"], ["ios", "dark"], ["android", "light"], ["android", "dark"]] as const)(
    "keeps one horizontal row and a reversible terminal button on %s in %s",
    (platform, theme) => {
      mocks.platform = platform;
      mocks.theme = theme;
      const host = document.createElement("div");
      const root = createRoot(host);
      const onToggle = vi.fn();
      const render = (selected: boolean, count: number | null = 2) => act(() => root.render(
        <ThreadListFilters
          gutter={0}
          environments={[{ environmentId: EnvironmentId.make("env-1"), label: "Mac" }]}
          projects={[{ key: "proj", label: "Mobile" }]}
          selectedEnvironmentId={null}
          selectedProjectKey="proj"
          onEnvironmentChange={vi.fn()}
          onProjectChange={vi.fn()}
          terminals={{ count, selected, onToggle }}
        />,
      ));
      try {
        render(false, null);
        const pending = host.querySelector('[aria-label="Terminals"]');
        expect(pending?.textContent).toBe("Terminals");
        render(false);
        const row = host.querySelector('[data-horizontal="true"][data-row-align="center"]')!;
        const button = row.querySelector<HTMLButtonElement>('[role="button"][aria-label="Terminals, 2 running"]');
        expect(button).toBe(pending);
        expect(button?.textContent).toContain("Terminals 2");
        expect(button?.getAttribute("aria-selected")).toBe("false");
        expect(button?.classList.contains("min-h-[44px]")).toBe(true);
        if (platform === "ios") {
          expect(button?.firstElementChild?.getAttribute("data-theme")).toBe(theme);
        } else {
          expect(button?.getAttribute("data-slop")).toBe("2");
          expect(button?.firstElementChild?.classList.contains("bg-card")).toBe(true);
        }
        expect(row.querySelector('[data-testid="thread-filters-machine-pill"]')).not.toBeNull();
        expect(row.textContent).toContain("Mobile");
        expect(row.querySelector('[aria-label="Reset thread filters"]')).not.toBeNull();
        expect(row.querySelector('[aria-label="All"], [aria-label="Priority"]')).toBeNull();
        act(() => button!.click());
        render(true);
        expect(row.contains(button)).toBe(true);
        expect(button?.getAttribute("aria-selected")).toBe("true");
        expect(button?.querySelector(".text-primary-foreground")).not.toBeNull();
        if (platform === "ios") {
          expect(button?.firstElementChild?.getAttribute("data-tint")).toBe("accent-primary");
        } else {
          expect(button?.firstElementChild?.classList.contains("bg-primary")).toBe(true);
        }
        expect(row.textContent).not.toContain("Mobile");
        act(() => button!.click());
        expect(onToggle).toHaveBeenCalledTimes(2);
        render(false);
        expect(row.textContent).toContain("Mobile");
      } finally {
        act(() => root.unmount());
        mocks.platform = "ios";
      }
    },
  );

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

describe("Projects sheet on a lane fleet (goat2_worktree_projects)", () => {
  // Owner report 2026-12-05: the phone's Projects picker listed 113 projects, mostly lane worktree folders, plus
  // "goat2" twice and the home folders. The rows below run the phone's own path: host cards -> shell projection
  // (client-runtime goat2/shellProjection.ts) -> the project list (Scratch read as in state/projects.ts) -> GOAT 1's
  // grouping -> the filter rows -> this sheet.
  const mac = EnvironmentId.make("env-mac");
  const vm = EnvironmentId.make("env-cursor");
  const machineLabels = new Map<string, string>([
    [mac, "juns-macbook-pro"],
    [vm, "cursor"],
  ]);
  const at = "2026-12-05T00:00:00Z";
  const goatKey = "github.com/goat-si/goat";
  const card = (id: string, cwd: string, checkout: { mainRoot?: string } | undefined, more: Record<string, unknown> = {}) =>
    ({
      id, kind: "human", title: id, projectId: null, botId: null, parent: null,
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd },
      engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
      followUpMode: "steer", archivedAt: null, updatedAt: at, epoch: "e", appliedSeq: 1, cardSeq: 1,
      ...(checkout === undefined ? {} : { checkout }),
      ...(checkout?.mainRoot ? { repositoryKey: goatKey } : {}),
      ...more,
    }) as unknown as ThreadCard;
  const project = (id: string, title: string, workspaceRoot: string, repositoryKey?: string) =>
    ({
      id, title, workspaceRoot, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null,
      ...(repositoryKey ? { repositoryIdentity: { canonicalKey: repositoryKey, locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${repositoryKey}.git` }, rootPath: workspaceRoot, name: repositoryKey.split("/").at(-1) } } : {}),
    }) as unknown as Project;

  // The Mac: goat2 registered, plus the other repositories the owner works in; old threads from before goat2 was
  // registered, and a lane worktree, carry no project.
  const macMain = "/Users/jun/Developer/goat2";
  const macProjects = [
    project("p-goat2", "goat2", macMain, goatKey),
    ...["opencodex", "goat-cu", "direction-board", "ima2-router", "aside", "pen", "paper", "kache"].map((name) =>
      project(`p-${name}`, name, `/Users/jun/Developer/${name}`, `github.com/goat-si/${name}`),
    ),
  ];
  const macCards = [
    card("mac-old", macMain, { mainRoot: macMain }),
    card("mac-lane", "/Users/jun/.goat2/worktrees/goat2/goat2_ts_web_perf-eee79b306c192e5d", { mainRoot: macMain }),
    card("mac-home", "/Users/jun", {}),
    card("mac-codex", "/Users/jun/.codex", {}),
  ];
  // A cloud lane machine where goat2 is not a registered project (no projects.json at all).
  const vmMain = "/home/ubuntu/Developer/goat2";
  const vmCards = [
    card("vm-lane", vmMain, { mainRoot: vmMain }, {
      workspace: { root: vmMain, worktreePath: "/home/ubuntu/.goat2/worktrees/goat2/goat2_w3_cua_perf_recla-f81377ba265f611b", mode: "worktree", managed: true, preparation: null },
    }),
    card("vm-sub-1", "/home/ubuntu/.goat2/worktrees/goat2/goat2_w3_cua_perf_recla-f81377ba265f611b", { mainRoot: vmMain }),
    card("vm-sub-2", "/home/ubuntu/.goat2/worktrees/goat2/goat2_pen_device_refuse-12d77c9cbd9ff855", { mainRoot: vmMain }),
    card("vm-sub-3", "/home/ubuntu/.goat2/worktrees/goat2_pr_host_methods-dd2b66e99e26503b/goat-b1ec2e04-410491561dc6e598", { mainRoot: vmMain }),
    card("vm-home", "/home/ubuntu", {}),
    // From a host that does not report checkouts yet.
    card("vm-old-host", "/home/ubuntu", undefined),
  ];

  function filterRows(mode: "repository" | "separate") {
    const projects: EnvironmentProject[] = [];
    const threads: EnvironmentThreadShell[] = [];
    for (const [environmentId, cards, real] of [[mac, macCards, macProjects], [vm, vmCards, []]] as const) {
      const snapshot = projectShellSnapshot(cards, real, environmentId);
      for (const shell of snapshot.projects) {
        projects.push({
          ...scopeProject(environmentId, shell),
          ...(isScratchProject(shell, GOAT2_NO_PROJECT_ROOT) ? { isScratch: true as const } : {}),
        });
      }
      for (const thread of snapshot.threads) threads.push(presentThreadShell(environmentId, thread));
    }
    const scopes = buildHomeProjectScopes({ projects, environmentId: null, projectGroupingMode: mode });
    return labelProjectFilterOptions({
      options: homeProjectFilterOptions(scopes, threads),
      scopes,
      environmentLabels: machineLabels,
      remoteMachineNames: new Map(),
    });
  }

  function openSheet(rows: ReturnType<typeof filterRows>) {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <ThreadListFilters
          gutter={16}
          environments={[...machineLabels].map(([environmentId, label]) => ({ environmentId: EnvironmentId.make(environmentId), label }))}
          projects={rows}
          selectedEnvironmentId={null}
          selectedProjectKey={null}
          onEnvironmentChange={vi.fn()}
          onProjectChange={vi.fn()}
        />,
      );
    });
    act(() => {
      (host.querySelector('[data-testid="thread-filters-project-picker-trigger"]') as HTMLButtonElement).click();
    });
    const options = [...host.querySelectorAll('[data-testid^="project-picker-option-"]')]
      .filter((option) => option.getAttribute("data-testid") !== "project-picker-option-all")
      .map((option) => option.getAttribute("aria-label") ?? "");
    return { host, root, options };
  }

  beforeEach(() => resetFleetUiState());

  it("lists one goat2 for both machines, named by machine, one No project, and no worktree or home folder", () => {
    const { root, options } = openSheet(filterRows("repository"));
    expect(options.filter((label) => /^goat2\b/.test(label))).toEqual(["goat2, juns-macbook-pro, cursor"]);
    expect(options.filter((label) => label === "No project")).toHaveLength(1);
    expect(options.filter((label) => /goat2_|goat-b1ec|worktrees|^(jun|ubuntu|codex|\.codex)\b/.test(label))).toEqual([]);
    expect(options).toHaveLength(10);
    act(() => root.unmount());
  });

  it("keeps one goat2 per machine, each named by its machine, when projects are not grouped by repository", () => {
    const { root, options } = openSheet(filterRows("separate"));
    expect(options.filter((label) => /^goat2\b/.test(label)).sort()).toEqual(["goat2, cursor", "goat2, juns-macbook-pro"]);
    expect(options.filter((label) => /goat2_|goat-b1ec|worktrees|^(jun|ubuntu|codex|\.codex)\b/.test(label))).toEqual([]);
    act(() => root.unmount());
  });
});
