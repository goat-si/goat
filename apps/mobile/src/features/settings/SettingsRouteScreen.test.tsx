// @vitest-environment jsdom
import { hashSource } from "generaltranslation/id";
import { act, createContext, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import en from "../../i18n/translations/en.json";
import ko from "../../i18n/translations/ko.json";

type Translate = (source: string, vars?: Record<string, unknown>) => string;

const mocks = vi.hoisted(() => ({
  gt: ((source: string) => source) as (source: string, vars?: Record<string, unknown>) => string,
  savedConnectionsById: {} as Record<string, unknown>,
  botSupported: false,
  compactTabs: false,
  bottomInsets: [] as number[],
  selectedTargets: [] as Array<{ environmentId: string; entry: { target: { _tag: string } } }>,
  fleetMachines: [] as Array<{ readonly environmentId: string }>,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Linking: { openURL: vi.fn(async () => {}) },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
  useNavigationState: (select: (state: { routes: { name: string }[] }) => unknown) =>
    select({ routes: [{ name: "Settings" }] }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@goat2/client/goat-connect", () => ({
  GOAT_CONNECT_COMING_SOON: {
    title: "GOAT Connect",
    status: "Unavailable",
    description: "Connect with Tailscale for now.",
    guideUrl: "https://tailscale.com/kb/1017/install",
  },
  isGoatConnectEnabled: () => false,
}));
vi.mock("../cloud/publicConfig", () => ({ hasCloudPublicConfig: () => false }));
vi.mock("../../state/environments", () => ({ useEnvironments: () => ({ environments: [] }) }));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({ savedConnectionsById: mocks.savedConnectionsById }),
}));
vi.mock("../../state/use-fleet-machine-counts", () => ({
  useFleetMachineCounts: () => ({
    pairedTotal: Object.keys(mocks.savedConnectionsById).length,
    pairedOnline: Object.keys(mocks.savedConnectionsById).length,
    fleetTotal: mocks.fleetMachines.length,
    fleetOnline: mocks.fleetMachines.length,
  }),
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    selectedTargets: mocks.selectedTargets,
    projectGroups: [],
    selectedProjectKey: null,
  }),
}));
vi.mock("../goat-bot/useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => ({ supported: mocks.botSupported }),
}));
vi.mock("../workspace/navigation-tab-order", () => ({
  navigationCustomizationAvailable: () => false,
  overflowNavigationTabs: () => [],
}));
vi.mock("../workspace/navigation-tabs", () => ({
  NAVIGATION_TAB_ICONS: {},
  WORKSPACE_TAB_LABELS: {},
  useNavigationTabOrder: () => [],
  useHiddenNavigationTabs: () => [],
}));
vi.mock("../workspace/workspace-selection-store", () => ({ currentWorkspaceSelections: () => ({}) }));
vi.mock("../workspace/workspace-tab-navigation", () => ({ rememberedSettingsPage: () => null }));
vi.mock("../workspace/useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => vi.fn() }));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
vi.mock("../workspace/useWorkspaceSurface", () => ({ useWorkspaceSurface: () => ({ className: "" }) }));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => mocks.compactTabs,
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: false } }),
}));
vi.mock("../../native/native-layout-metrics", () => ({ useDeviceType: () => "phone" }));
vi.mock("../../native/v5-workspace-context", async () => {
  const { createContext: create } = await import("react");
  return { NativePrimaryColumnContext: create(null) };
});
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
  ScreenScrollViewBottomInset: (props: { value: number; children?: ReactNode }) => {
    mocks.bottomInsets.push(props.value);
    return <>{props.children}</>;
  },
}));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { title: string }) => <p>{props.title}</p>,
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
// The real entry hides itself when the host cannot open Memory; here it always shows.
vi.mock("./SettingsMemoryEntryPoints", () => ({
  MemoryEnvironmentEntry: (props: { environmentId: string }) => (
    <button type="button">
      <span data-role="label">{`Memory · ${props.environmentId}`}</span>
    </button>
  ),
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { children?: ReactNode }) => <>{props.children}</>,
}));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  SettingsEnvironmentFilterHeader: () => null,
  AndroidSettingsEnvironmentFilter: () => null,
}));
vi.mock("./onboarding/MobileSetupChecklistSection", () => ({
  MobileSetupChecklistSection: () => null,
}));
vi.mock("./components/SettingsSection", async () => {
  const { createContext: create } = await import("react");
  return {
    SettingsSidebarContext: create(null),
    SettingsSection: (props: { title?: string; children?: ReactNode }) => (
      <section aria-label={props.title ?? "tabs"}>
        {props.title ? <h2>{props.title}</h2> : null}
        {props.children}
      </section>
    ),
  };
});
// What a person sees in a row: its label and, beside it, its value.
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: (props: { label: string; value?: string; disabled?: boolean }) => (
    <button type="button" disabled={props.disabled}>
      <span data-role="label">{props.label}</span>
      {props.value ? <span data-role="value">{props.value}</span> : null}
    </button>
  ),
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => mocks.gt,
  useLanguagePreference: () => "en",
}));
vi.mock("@goat2/client/locales", () => ({ nativeLanguageName: () => "English" }));
vi.mock("../../i18n/locales", () => ({ SUPPORTED_LOCALES: ["en", "ko"] }));

import { SettingsRouteScreen } from "./SettingsRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

/** Looks a string up the way GT does; a string the catalog lacks comes back marked. */
function catalogTranslate(catalog: Record<string, string>): Translate {
  return (source, vars) => {
    const key = hashSource({ source, dataFormat: "ICU" });
    const text = catalog[key] ?? `[missing: ${source}]`;
    return Object.entries(vars ?? {}).reduce(
      (out, [name, value]) => out.replaceAll(`{${name}}`, String(value)),
      text,
    );
  };
}

let container: HTMLDivElement;
let root: Root;

function render() {
  act(() => root.render(<SettingsRouteScreen />));
}

function sections() {
  return [...container.querySelectorAll("section")].map((section) => ({
    title: section.querySelector("h2")?.textContent ?? null,
    rows: [...section.querySelectorAll("button")].map((row) =>
      [row.querySelector('[data-role="label"]')?.textContent, row.querySelector('[data-role="value"]')?.textContent]
        .filter(Boolean)
        .join(" · "),
    ),
  }));
}

describe("Settings root list", () => {
  beforeEach(() => {
    mocks.gt = catalogTranslate(en);
    mocks.savedConnectionsById = {};
    mocks.botSupported = false;
    mocks.selectedTargets = [];
    mocks.fleetMachines = [];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("names paired hosts clearly and says None when nothing is paired", () => {
    render();
    expect(sections()[0]).toEqual({
      title: "Connections",
      rows: ["Account", "Paired hosts · None", "Notifications"],
    });
    expect(container.textContent).not.toContain("Environments");
  });

  it("counts paired hosts directly when no relayed fleet exists", () => {
    mocks.savedConnectionsById = { a: {}, b: {} };
    mocks.fleetMachines = [{ environmentId: "a" }, { environmentId: "b" }];
    render();
    expect(sections()[0]?.rows).toEqual(["Account", "Paired hosts · 2", "Notifications"]);
  });

  it("distinguishes 1 paired Hub from 21 fleet machines in both English and Korean", () => {
    mocks.savedConnectionsById = { hub: {} };
    mocks.fleetMachines = Array.from({ length: 21 }, (_, index) => ({
      environmentId: index === 0 ? "hub" : `remote:hub:peer-${index}`,
    }));
    render();
    expect(sections()[0]?.rows).toEqual([
      "Account",
      "Paired hosts · 1 · 21 in fleet",
      "Notifications",
    ]);

    mocks.gt = catalogTranslate(ko);
    render();
    expect(sections()[0]?.rows).toContain("연결된 호스트 · 1 · 전체 21대");
  });

  it("offers Memory for a GOAT 2 host under Projects & threads", () => {
    mocks.selectedTargets = [
      { environmentId: "goat2-mac", entry: { target: { _tag: "Goat2PenConnectionTarget" } } },
    ];
    render();
    expect(sections().find((section) => section.title === "Projects & threads")?.rows).toEqual([
      "Project grouping",
      "Thread behavior",
      "Follow-ups",
      "Archived threads",
      "Memory · goat2-mac",
    ]);
    expect(sections().some((section) => section.title === "Server settings")).toBe(false);
  });

  it("lists every page by the name its own page uses, in sentence case", () => {
    render();
    expect(sections().slice(1)).toEqual([
      { title: "Interface", rows: ["Appearance", "Language · English", "Keyboard", "Microphone"] },
      { title: "Automations", rows: ["Decision inbox"] },
      {
        title: "Projects & threads",
        rows: ["Project grouping", "Thread behavior", "Follow-ups", "Archived threads"],
      },
      { title: "App", rows: ["About GOAT 2"] },
    ]);
  });

  it("shows every title and row in Korean when the app is in Korean", () => {
    mocks.gt = catalogTranslate(ko);
    mocks.botSupported = true;
    render();
    const text = container.textContent ?? "";
    expect(text).not.toContain("[missing:");
    for (const english of [
      "Paired hosts",
      "Interface",
      "Automations",
      "Projects & threads",
      "Microphone",
      "Decision inbox",
      "Project grouping",
      "Thread behavior",
      "Follow-ups",
      "Archived threads",
      "About GOAT 2",
      "None",
    ]) {
      expect(text).not.toContain(english);
    }
    expect(sections().map((section) => section.title)).toEqual([
      "연결",
      "인터페이스",
      "자동화",
      "프로젝트 및 스레드",
      "앱",
    ]);
  });

  // Regression: GMOB-10 — compact iOS phones must reserve enough bottom inset to clear the Muse dock.
  it("reserves full floating dock clearance in ScreenScrollViewBottomInset on compact iOS phones", () => {
    mocks.compactTabs = true;
    mocks.bottomInsets = [];
    render();
    expect(mocks.bottomInsets.at(-1)).toBe(98);
    mocks.compactTabs = false;
  });

  it("matches the renamed Paired hosts row via localized former Machines query (e.g. Korean 기기)", async () => {
    const { filterSettingsSections } = await import("./settings-search");
    const koTranslate = catalogTranslate(ko);
    const results = filterSettingsSections(
      [
        {
          title: koTranslate("Connections"),
          rows: [
            {
              id: "SettingsEnvironments",
              label: koTranslate("Paired hosts"),
              searchTerms: [koTranslate("Machines")],
            },
          ],
        },
      ],
      "기기",
    );
    expect(results).toHaveLength(1);
    expect(results[0]?.rows[0]?.id).toBe("SettingsEnvironments");
  });
});
