// Owner P0 2026-12-12: tapping "on jun's MacBook Pro >" in New Thread showed only that machine. The picker lists the
// paired machine and every machine of its fleet with its status, and picking one opens it for the new thread.
import { EnvironmentId } from "@goat2/contracts";
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  flow: null as unknown,
  goBack: vi.fn(),
  dispatch: vi.fn(),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    testID?: string;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      data-testid={props.testID}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: mocks.goBack, dispatch: mocks.dispatch, isFocused: () => true }),
  StackActions: {
    replace: (name: string, params?: unknown) => ({ type: "REPLACE", payload: { name, params } }),
  },
}));
vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("@legendapp/list/react-native", () => ({ LegendList: () => null }));
vi.mock("./new-task-flow-provider", () => ({ useNewTaskFlow: () => mocks.flow }));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({ onReconnectEnvironment: vi.fn() }),
  useSavedRemoteConnections: () => ({
    savedConnectionsById: { home: { environmentId: "home", environmentLabel: "jun's MacBook Pro" } },
  }),
  setPendingConnectionError: vi.fn(),
}));
vi.mock("../../state/presentation", () => ({
  useEnvironmentPresentation: () => ({
    presentation: { connection: { phase: "connected", error: null }, serverConfig: null },
  }),
}));
vi.mock("../connection/ConnectionDiagnosisDetails", () => ({
  useConnectionDiagnosis: () => ({ diagnosis: null, state: {} }),
  ConnectionDiagnosisDetails: () => null,
}));
vi.mock("../connection/environmentStatusText", () => ({ environmentStatusText: () => "Connected" }));
vi.mock("../connection/ConnectionStatusDot", () => ({
  ConnectionStatusDot: (props: { state: string }) => <i data-dot={props.state} />,
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({ EnvironmentMachineSymbol: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <i data-busy="" /> }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: (props: { children?: ReactNode }) => <>{props.children}</>,
}));
vi.mock("../../components/ui/SearchField", () => ({ SearchField: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/Toolbar", () => ({ Toolbar: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/SelectionRow", () => ({ SelectionRow: () => null }));
vi.mock("../../components/ui/ThemedSwitch", () => ({ ThemedSwitch: () => null }));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../native/use-native-mail-search-toolbar", () => ({ useNativeMailSearchToolbar: () => null }));
vi.mock("../layout/native-mail-search-toolbar", () => ({
  createNativeMailSearchToolbarItem: () => null,
  NATIVE_MAIL_SEARCH_TOOLBAR_CONTENT_INSET: 0,
}));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../../state/vcs", () => ({ vcsEnvironment: {} }));
vi.mock("../../state/queries", () => ({
  useDebouncedValue: (value: unknown) => value,
  usePaginatedBranches: () => ({ refs: [], data: null, isPending: false }),
}));
vi.mock("./checkout-new-task-branch", () => ({ checkoutNewTaskBranch: vi.fn() }));

import { remoteMachineKey } from "../../lib/fleetMachineKey";
import { NewTaskEnvironmentPickerRouteScreen } from "./NewTaskContextPickerScreens";
import type { NewTaskFleetMachine } from "./new-task-fleet-machines";

const HOME = EnvironmentId.make("home");
const fleet = (nodeId: string, status: NewTaskFleetMachine["status"]): NewTaskFleetMachine => ({
  environmentId: remoteMachineKey(HOME, nodeId),
  transportEnvironmentId: HOME,
  machine: { nodeId, name: nodeId },
  label: nodeId,
  status,
});

function render(outcome: "switched" | "chooseProject") {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.clearAllMocks();
  const switchToFleetMachine = vi.fn(async () => outcome);
  const machines = [fleet("lidge", "online"), fleet("mac-studio", "connecting"), fleet("macmini", "offline")];
  mocks.flow = {
    environments: [
      { environmentId: HOME, environmentLabel: "jun's MacBook Pro" },
      ...machines.map((machine) => ({
        environmentId: machine.environmentId,
        environmentLabel: machine.label,
        fleet: machine,
      })),
    ],
    selectedEnvironmentId: HOME,
    switchingToEnvironmentId: null,
    switchEnvironment: vi.fn(async () => true),
    switchToFleetMachine,
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<NewTaskEnvironmentPickerRouteScreen />));
  return { container, root, switchToFleetMachine };
}

it("lists the paired machine and its fleet with each machine's status and relaying machine", () => {
  const { container, root } = render("switched");
  const rows = [...container.querySelectorAll("button[aria-label]")]
    .map((button) => button.getAttribute("aria-label"))
    .filter((label) => !label?.startsWith("Show connection details"));
  expect(rows).toEqual([
    "jun's MacBook Pro, Connected",
    "lidge, Online · via jun's MacBook Pro",
    "mac-studio, Connecting · via jun's MacBook Pro",
    "macmini, Offline · via jun's MacBook Pro",
  ]);
  const macmini = container.querySelector<HTMLButtonElement>('[data-testid="new-task-fleet-machine-macmini"]');
  expect(macmini?.disabled).toBe(true);
  expect(
    container.querySelector('[data-testid="new-task-fleet-machine-lidge"] [data-dot]')?.getAttribute("data-dot"),
  ).toBe("connected");
  act(() => root.unmount());
});

it("opens a picked fleet machine and returns to the draft", async () => {
  const { container, root, switchToFleetMachine } = render("switched");
  await act(async () =>
    container.querySelector<HTMLButtonElement>('[data-testid="new-task-fleet-machine-lidge"]')!.click(),
  );
  expect(switchToFleetMachine).toHaveBeenCalledWith(remoteMachineKey(HOME, "lidge"));
  expect(mocks.goBack).toHaveBeenCalledTimes(1);
  expect(mocks.dispatch).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("asks for one of the picked machine's projects when it has no copy of the draft's project", async () => {
  const { container, root } = render("chooseProject");
  await act(async () =>
    container.querySelector<HTMLButtonElement>('[data-testid="new-task-fleet-machine-mac-studio"]')!.click(),
  );
  expect(mocks.goBack).not.toHaveBeenCalled();
  expect(mocks.dispatch).toHaveBeenCalledWith({
    type: "REPLACE",
    payload: { name: "NewTaskProject", params: { machine: remoteMachineKey(HOME, "mac-studio") } },
  });
  act(() => root.unmount());
});
