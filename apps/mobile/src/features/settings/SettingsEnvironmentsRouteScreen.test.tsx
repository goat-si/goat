// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
const mocks = vi.hoisted(() => ({
  platform: "ios",
  navigate: vi.fn(),
  connectedEnvironments: [] as Array<{
    readonly environmentId: EnvironmentId;
    readonly environmentLabel: string;
    readonly displayUrl: string;
    readonly connectionState: string;
    readonly isEnabled: boolean;
    readonly isRelayManaged: boolean;
    readonly connectionError: string | null;
    readonly connectionErrorTraceId: string | null;
  }>,
  legendListProps: null as {
    readonly data: ReadonlyArray<unknown>;
    readonly hasRefreshControl: boolean;
  } | null,
  relaySession: null as { readonly accountId: string } | null,
  hubLoaded: true,
}));

vi.mock("react-native", () => ({
  Platform: { get OS() { return mocks.platform; } },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="modal">{props.children}</div> : null,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  RefreshControl: () => <div data-testid="refresh-control" />,
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.disabled ? undefined : props.onPress}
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
    ListHeaderComponent?: ReactNode;
    ListFooterComponent?: ReactNode;
    refreshControl?: ReactNode;
  }) => {
    mocks.legendListProps = {
      data: props.data,
      hasRefreshControl: Boolean(props.refreshControl),
    };
    return (
      <div data-testid="settings-environments-legend-list">
        <div data-testid="list-header">{props.ListHeaderComponent}</div>
        {props.data.map((item, index) => (
          <div key={props.keyExtractor(item)} data-testid={`env-row-${index}`}>
            {props.renderItem({ item, index })}
          </div>
        ))}
        <div data-testid="list-footer">{props.ListFooterComponent}</div>
      </div>
    );
  },
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 20, left: 0 }),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => mocks.relaySession,
}));
vi.mock("../../components/ui/OnboardingDiagnosticsBanner", () => ({
  OnboardingDiagnosticsBanner: (props: { error: unknown }) => (
    <div data-testid="onboarding-diagnostics-banner">{String(props.error ?? "")}</div>
  ),
}));
vi.mock("@goat2/client/goat-connect", () => ({
  isGoatConnectEnabled: () => true,
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-icon": "#000" }),
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: {
    title: string;
    children?: ReactNode;
    actions?: ReadonlyArray<{ accessibilityLabel?: string; disabled?: boolean; onPress?: () => void }>;
  }) => (
    <div data-testid="settings-screen" data-title={props.title}>
      <h1>{props.title}</h1>
      {props.actions?.map((action, idx) => (
        <button
          key={idx}
          type="button"
          aria-label={action.accessibilityLabel}
          disabled={action.disabled}
          onClick={action.disabled ? undefined : action.onPress}
        />
      ))}
      {props.children}
    </div>
  ),
}));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: (props: { children: (open: () => void) => ReactNode }) => (
    <div>{props.children(() => {})}</div>
  ),
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({
  AndroidHeaderIconButton: () => null,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
// MachinePill renders the glass Chip (expo-glass-effect is native-only)
vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: { label: string; leadingContent?: ReactNode }) => (
    <span>
      {props.leadingContent}
      {props.label}
    </span>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  AppTextInput: (props: { value?: string; onChangeText?: (value: string) => void }) => (
    <input value={props.value ?? ""} onChange={(e) => props.onChangeText?.(e.currentTarget.value)} />
  ),
}));
vi.mock("../connection/ConnectionEnvironmentRow", () => ({
  ConnectionEnvironmentRow: (props: {
    environment: { environmentLabel: string };
    onToggle: () => void;
  }) => (
    <button type="button" onClick={props.onToggle}>
      {props.environment.environmentLabel}
    </button>
  ),
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({
    primary: "env-1",
    localName: "Mac Studio",
    localNodeId: "env-1",
    hubNodeId: null,
    fleetKnown: true,
    machines: [],
    settings: { defaultExecutionMachine: "last", canWrite: true },
  }),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children: ReactNode }) => <section>{children}</section>,
}));
vi.mock("../connection/PullRequestRoutingSettings", () => ({
  PullRequestRoutingSettings: () => <div data-testid="pr-routing" />,
}));
vi.mock("../connection/environmentSections", () => ({
  splitEnvironmentSections: (input: { connectedEnvironments: ReadonlyArray<unknown> }) => ({
    localEnvironments: input.connectedEnvironments,
    connectedCloudEnvironments: [],
  }),
}));
vi.mock("../connection/hubEnvironment", () => ({
  selectHubEnvironmentId: (envs: ReadonlyArray<{ environmentId: EnvironmentId }>) =>
    envs[0]?.environmentId ?? null,
}));
vi.mock("../connection/useStoredHubEnvironment", () => ({
  useStoredHubEnvironment: () => ({ storedHubId: null, loaded: mocks.hubLoaded, error: null }),
}));
vi.mock("./HubAccessNotice", () => ({
  HubAccessNotice: () => null,
}));
vi.mock("../../state/workspace", () => ({
  useConnectionsReady: () => true,
  useWorkspaceState: () => ({ environments: mocks.connectedEnvironments }),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({
    connectedEnvironments: mocks.connectedEnvironments,
    onReconnectEnvironment: vi.fn(),
    onRemoveEnvironmentPress: vi.fn(),
    onSetEnvironmentEnabled: vi.fn(),
    onUpdateEnvironment: vi.fn(),
  }),
}));
vi.mock("../../state/relay", () => ({
  relayEnvironmentDiscovery: { refresh: Symbol("refresh") },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => {}),
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: Symbol("summary") },
  environmentThreadShells: {},
}));

import { SafeGTContext } from "../../i18n/safeGT";
import { CONNECT_HUB_COPY, resolveConnectHubIntent } from "../connection/connectHubIntent";
import { SettingsEnvironmentsRouteScreen } from "./SettingsEnvironmentsRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("SettingsEnvironmentsRouteScreen virtualization and i18n", () => {
  beforeEach(() => {
    mocks.navigate.mockReset();
    mocks.legendListProps = null;
    mocks.relaySession = { accountId: "acct-1" };
    mocks.connectedEnvironments = [
      {
        environmentId: EnvironmentId.make("env-1"),
        environmentLabel: "Mac Studio",
        displayUrl: "10.0.0.1",
        connectionState: "connected",
        isEnabled: true,
        isRelayManaged: false,
        connectionError: null,
        connectionErrorTraceId: null,
      },
      {
        environmentId: EnvironmentId.make("env-2"),
        environmentLabel: "Linux Box",
        displayUrl: "10.0.0.2",
        connectionState: "offline",
        isEnabled: true,
        isRelayManaged: false,
        connectionError: null,
        connectionErrorTraceId: null,
      },
    ];
  });

  it.each(["ios", "android"])("shows the default machine under Machines on %s", (platform) => {
    mocks.platform = platform;
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => root.render(createElement(SettingsEnvironmentsRouteScreen)));
      expect(host.textContent).toContain("Default machine");
      expect(host.textContent).toContain("Last used");
    } finally {
      act(() => root.unmount());
      mocks.platform = "ios";
    }
  });

  it("renders local environments in a virtualized LegendList with header, footer, RefreshControl, and localized labels", () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        createElement(
          SafeGTContext.Provider,
          {
            value: (source: string, vars?: Readonly<Record<string, unknown>>) => {
              const formatted = vars
                ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
                    vars[key] === undefined ? match : String(vars[key]),
                  )
                : source;
              return `[i18n:${formatted}]`;
            },
          },
          createElement(SettingsEnvironmentsRouteScreen),
        ),
      );
    });

    expect(host.querySelector('[data-testid="settings-environments-legend-list"]')).not.toBeNull();
    expect(mocks.legendListProps?.data).toHaveLength(2);
    expect(mocks.legendListProps?.hasRefreshControl).toBe(true);
    expect(host.querySelector('[data-testid="env-row-0"]')?.textContent).toContain("Mac Studio");
    expect(host.querySelector('[data-testid="env-row-1"]')?.textContent).toContain("Linux Box");
    expect(host.querySelector('[data-testid="pr-routing"]')).not.toBeNull();

    const text = host.textContent ?? "";
    expect(text).toContain("[i18n:Machines]");
    expect(text).toContain("[i18n:Change machine]");
    expect(text).toContain("[i18n:1/2 online]");
    expect(text).toContain("[i18n:Advanced]");
    expect(text).toContain("[i18n:Pair another machine]");

    act(() => root.unmount());
  });
});

describe("SettingsEnvironmentsRouteScreen names machines and shows what to do before the first pairing", () => {
  const identity = (source: string, vars?: Readonly<Record<string, unknown>>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source;

  function render() {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        createElement(
          SafeGTContext.Provider,
          { value: identity },
          createElement(SettingsEnvironmentsRouteScreen),
        ),
      );
    });
    return { host, unmount: () => act(() => root.unmount()) };
  }

  function press(host: Element, label: string) {
    const button = [...host.querySelectorAll("button")].find(
      (candidate) =>
        candidate.getAttribute("aria-label") === label || candidate.textContent?.trim() === label,
    );
    if (!button) throw new Error(`no button "${label}"`);
    act(() => button.click());
  }

  beforeEach(() => {
    mocks.navigate.mockReset();
    mocks.relaySession = null;
    mocks.connectedEnvironments = [];
  });

  it("explains that nothing is paired and offers one way to pair", () => {
    const { host, unmount } = render();
    const header = host.querySelector('[data-testid="list-header"]')?.textContent ?? "";
    const footer = host.querySelector('[data-testid="list-footer"]')?.textContent ?? "";

    expect(host.querySelector("h1")?.textContent).toBe("Machines");
    expect(header).toContain("No machine paired");
    expect(header).toContain("Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.");
    expect(header).toContain("Pair a machine");
    expect(footer).not.toContain("Pair another machine");
    expect(host.textContent).not.toMatch(/hub|server|environment/i);

    press(host.querySelector('[data-testid="list-header"]')!, "Pair a machine");
    expect(mocks.navigate).toHaveBeenCalledWith("SettingsEnvironmentNew", { intent: "hub" });
    unmount();
  });

  it("labels each entry with the title of the page it opens once a machine is paired", () => {
    mocks.connectedEnvironments = [
      {
        environmentId: EnvironmentId.make("env-1"),
        environmentLabel: "Mac Studio",
        displayUrl: "10.0.0.1",
        connectionState: "connected",
        isEnabled: true,
        isRelayManaged: false,
        connectionError: null,
        connectionErrorTraceId: null,
      },
    ];
    const { host, unmount } = render();
    const header = host.querySelector('[data-testid="list-header"]')?.textContent ?? "";

    expect(header).not.toContain("No machine paired");
    expect(header).toContain("Change machine");
    expect(header).toContain("Mac Studio");
    expect(host.textContent).not.toMatch(/hub|server|environment/i);

    press(host, "Pair another machine");
    expect(mocks.navigate).toHaveBeenLastCalledWith("SettingsEnvironmentNew", { intent: "add-server" });
    press(host, "Change machineMac Studio");
    expect(mocks.navigate).toHaveBeenLastCalledWith("SettingsEnvironmentNew", {
      intent: "change-hub",
      replaceEnvironmentId: EnvironmentId.make("env-1"),
    });
    unmount();
  });

  it.each([
    ["nothing paired", 0, "Pair a machine"],
    ["a machine paired", 1, "Change machine"],
  ])("with %s, the header + is named after the page it opens", (_case, paired, label) => {
    mocks.connectedEnvironments = paired
      ? [
          {
            environmentId: EnvironmentId.make("env-1"),
            environmentLabel: "Mac Studio",
            displayUrl: "10.0.0.1",
            connectionState: "connected",
            isEnabled: true,
            isRelayManaged: false,
            connectionError: null,
            connectionErrorTraceId: null,
          },
        ]
      : [];
    const { host, unmount } = render();
    const plus = host.querySelector('[data-testid="settings-screen"] > button');
    expect(plus?.getAttribute("aria-label")).toBe(label);
    act(() => (plus as HTMLButtonElement).click());
    const [route, params] = mocks.navigate.mock.lastCall ?? [];
    expect(route).toBe("SettingsEnvironmentNew");
    // The pairing page picks its title from these params, as ConnectionsNewRouteScreen does.
    const intent = resolveConnectHubIntent({
      intent: (params as { intent?: string } | undefined)?.intent,
      savedEnvironmentCount: paired,
    });
    expect(CONNECT_HUB_COPY[intent].title).toBe(label);
    unmount();
  });
});

it("keeps the header + off until the saved machine is read, like the pairing row", () => {
  mocks.hubLoaded = false;
  mocks.connectedEnvironments = [];
  mocks.navigate.mockReset();
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(SettingsEnvironmentsRouteScreen)));
    const plus = host.querySelector<HTMLButtonElement>('[data-testid="settings-screen"] > button');
    expect(plus?.disabled).toBe(true);
    act(() => plus?.click());
    expect(mocks.navigate).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    mocks.hubLoaded = true;
  }
});
