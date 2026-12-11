// @vitest-environment jsdom
import {
  EnvironmentId,
  ProviderInstanceId,
  type HostStatusEntry,
  type HubNode,
  type OpenCodexChildSetup,
  ThreadId,
} from "@goat2/contracts";
import { useSyncExternalStore, act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("@goat2/client/goat-connect", async (original) => ({
  ...(await original<typeof import("@goat2/client/goat-connect")>()),
  isGoatConnectEnabled: () => true,
}));

type Target = {
  environmentId: string;
  label: string;
  serverConfig?: {
    settings: {
      hub: { enabled: boolean; autoJoinCloudMachines: boolean; connectDevicesHubProxy?: boolean };
    };
    environment?: { capabilities: { hubProxy?: boolean } };
  };
};
const state = vi.hoisted(() => ({
  revision: 0,
  listeners: new Set<() => void>(),
  environments: [] as Target[],
  selectedTargets: [] as Target[],
  selectedIds: null as Set<string> | null,
  sessionPermissions: null as string[] | null,
  navigate: vi.fn(),
  hosts: [] as HostStatusEntry[],
  hostsError: null as string | null,
  refreshHosts: vi.fn(),
  query: vi.fn(),
  check: vi.fn(),
  remove: vi.fn(),
  dismiss: vi.fn(),
  updateSettings: vi.fn(),
  setOptIn: vi.fn(),
  completeChild: vi.fn(),
  appState: "active",
  appStateListeners: new Set<() => void>(),
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return state.appState;
    },
    addEventListener: (_event: string, listener: () => void) => {
      state.appStateListeners.add(listener);
      return { remove: () => state.appStateListeners.delete(listener) };
    },
  },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { checked?: boolean };
  }) => (
    <button
      type="button"
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      aria-checked={props.accessibilityState?.checked}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/ThemedSwitch", () => ({
  ThemedSwitch: (props: {
    value: boolean;
    disabled?: boolean;
    accessibilityLabel?: string;
    onValueChange: (value: boolean) => void;
  }) => (
    <button
      type="button"
      role="switch"
      aria-label={props.accessibilityLabel}
      aria-checked={props.value}
      disabled={props.disabled}
      onClick={() => props.onValueChange(!props.value)}
    />
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: ({ children }: { children?: ReactNode }) => <main>{children}</main>,
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: state.environments }),
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    selectedTargets: state.selectedTargets,
    selectedIds: state.selectedIds,
    availableTargets: state.environments,
  }),
}));
vi.mock("../../state/server", async () => {
  const { Atom } = await import("effect/reactivity");
  const permissionAtom = () => Atom.make(true);
  return {
    serverEnvironment: {
      hubNodesLive: (target: unknown) => target,
      hubMachinesList: (target: { environmentId: string }) => ({ machines: target.environmentId }),
      hostStatus: (target: { environmentId: string }) => ({ hostStatus: target.environmentId }),
      checkHubNodes: Object.assign(state.check, { permissionAtom }),
      removeHubNode: Object.assign(state.remove, { permissionAtom }),
      dismissHubNodeNotice: Object.assign(state.dismiss, { permissionAtom }),
      updateSettings: Object.assign(state.updateSettings, { permissionAtom }),
      setHubDeviceChildOptIn: Object.assign(state.setOptIn, { permissionAtom }),
      setupOpenCodexChild: Object.assign(state.completeChild, { permissionAtom }),
    },
  };
});
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (target: unknown) => {
    useSyncExternalStore(
      (listener) => {
        state.listeners.add(listener);
        return () => state.listeners.delete(listener);
      },
      () => state.revision,
    );
    return state.query(target);
  },
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: (command: unknown) => command }));
vi.mock("../../state/session", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    environmentSession: {
      sessionStateAtom: () =>
        Atom.make(
          state.sessionPermissions === null
            ? AsyncResult.initial(true)
            : AsyncResult.success({
                authenticated: true,
                scopes: [],
                permissions: state.sessionPermissions,
              }),
        ),
    },
  };
});
vi.mock("@react-navigation/native", async () => {
  const { useEffect } = await import("react");
  return {
    useNavigation: () => ({ navigate: state.navigate }),
    // The settings screen stays focused for these tests.
    useFocusEffect: (effect: () => void | (() => void)) => useEffect(effect, [effect]),
  };
});

import { SettingsHubNodesRouteScreen } from "./SettingsHubNodesRouteScreen";

it("clears the hub minute clock while the app is backgrounded", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  const intervals = vi.spyOn(globalThis, "setInterval");
  const clear = vi.spyOn(globalThis, "clearInterval");
  const first = { environmentId: "hub-a", label: "Home hub" };
  state.environments = [first];
  state.selectedTargets = [first];
  state.query.mockImplementation((target: object) =>
    "machines" in target ? { data: { machines: [] }, error: null, refresh: vi.fn() } :
    "hostStatus" in target ? { data: { hosts: [] }, error: null, cause: null, isSuccess: true, refresh: state.refreshHosts } :
    { data: { nodes: [], notices: [] }, error: null, cause: null });
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(<SettingsHubNodesRouteScreen />));
    expect(state.appStateListeners.size).toBeGreaterThan(0);
    const minuteIndex = intervals.mock.calls.map((call) => call[1]).lastIndexOf(60_000);
    expect(minuteIndex).toBeGreaterThanOrEqual(0);
    const minuteTimer = intervals.mock.results[minuteIndex]?.value;
    const initialCalls = intervals.mock.calls.length;
    state.appState = "background";
    await act(async () => { for (const listener of state.appStateListeners) listener(); });
    expect(clear).toHaveBeenCalledWith(minuteTimer);
    state.appState = "active";
    await act(async () => { for (const listener of state.appStateListeners) listener(); });
    expect(intervals.mock.calls.length).toBeGreaterThan(initialCalls);
  } finally {
    await act(async () => root.unmount());
    vi.restoreAllMocks();
    vi.useRealTimers();
  }
});
