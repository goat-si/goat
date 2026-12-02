// @vitest-environment jsdom
import { EnvironmentId } from "@goat/contracts";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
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
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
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
vi.mock("@goat/shared/goatConnect", () => ({
  isGoatConnectEnabled: () => true,
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-icon": "#000" }),
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: {
    title: string;
    children?: ReactNode;
    actions?: ReadonlyArray<{ accessibilityLabel?: string; onPress?: () => void }>;
  }) => (
    <div data-testid="settings-screen" data-title={props.title}>
      <h1>{props.title}</h1>
      {props.actions?.map((action, idx) => (
        <button key={idx} type="button" aria-label={action.accessibilityLabel} onClick={action.onPress} />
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
vi.mock("../connection/CloudEnvironmentRows", () => ({
  CloudEnvironmentRows: () => <div data-testid="cloud-rows" />,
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
  useStoredHubEnvironment: () => ({ storedHubId: null, loaded: true, error: null }),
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
    expect(host.querySelector('[data-testid="cloud-rows"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="pr-routing"]')).not.toBeNull();

    const text = host.textContent ?? "";
    expect(text).toContain("[i18n:Environments]");
    expect(text).toContain("[i18n:Change hub]");
    expect(text).toContain("[i18n:1/2 online]");
    expect(text).toContain("[i18n:Advanced]");
    expect(text).toContain("[i18n:Add another server]");

    act(() => root.unmount());
  });
});
