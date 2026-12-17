import type { ReactNode } from "react";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { vi } from "vite-plus/test";

const { Children, MockPenPairingBusyError, harness } = vi.hoisted(() => {
  class MockPenPairingBusyError extends Error {
    constructor() {
      super("Pen pairing already in progress");
      this.name = "PenPairingBusyError";
    }
  }
  return {
    Children: ({ children }: { children?: ReactNode }) => <>{children}</>,
    MockPenPairingBusyError,
    harness: {
      connect: vi.fn(),
      remember: vi.fn(),
      remove: vi.fn(),
      leave: vi.fn(),
      alert: vi.fn(),
      haptic: vi.fn(async (_type: string) => {}),
      confirm: vi.fn(),
      setOptions: vi.fn(),
      createMobilePenPairing: vi.fn(),
      getMobilePenMachines: vi.fn(),
      penMachinesList: vi.fn(),
      recoverMachineIdentities: vi.fn(),
      revalidateMachineIdentity: vi.fn(),
      cameraPermission: null as { granted: boolean; status: string; canAskAgain: boolean } | null,
      requestCameraPermission: vi.fn(async () => ({
        granted: true,
        status: "granted",
        canAskAgain: true,
      })),
      getCameraPermission: vi.fn(async () => ({
        granted: true,
        status: "granted",
        canAskAgain: true,
      })),
      onBarcodeScanned: null as ((result: { data: string }) => void) | null,
      torch: undefined as boolean | undefined,
      scrollProps: null as Record<string, unknown> | null,
      headerHeight: undefined as number | undefined,
      dismissKeyboard: vi.fn(),
      scrollTo: vi.fn(),
      scrollToEnd: vi.fn(),
      clipboardText: "",
      clipboardRead: null as (() => Promise<string>) | null,
      clipboardHasText: null as boolean | null,
      clearConsumedPairingLink: vi.fn(async (_pasted: string) => true),
      isDevice: true,
      appVariant: "production" as string | undefined,
      notificationStatus: "enabled" as "checking" | "enabled" | "disabled" | "unsupported",
      appStateListeners: new Set<(state: string) => void>(),
      backHandlers: new Set<() => boolean>(),
      beforeRemoveListeners: new Set<(event: { preventDefault: () => void; data: { action: unknown } }) => void>(),
      openSettings: vi.fn(),
    },
  };
});

vi.mock("expo-clipboard", () => ({
  getStringAsync: vi.fn(() => harness.clipboardRead?.() ?? Promise.resolve(harness.clipboardText)),
  hasStringAsync: vi.fn(async () => harness.clipboardHasText ?? harness.clipboardText.length > 0),
}));
vi.mock("../src/features/connection/consumedPairingClipboard", () => ({
  clearConsumedPairingLink: (pasted: string) => harness.clearConsumedPairingLink(pasted),
}));
vi.mock("expo-constants", () => ({
  default: {
    get expoConfig() {
      return { extra: { appVariant: harness.appVariant } };
    },
  },
}));
vi.mock("expo-device", () => ({
  get isDevice() {
    return harness.isDevice;
  },
}));
vi.mock("../src/lib/useNotificationPermissionStatus", () => ({
  useNotificationPermissionStatus: () => [harness.notificationStatus, vi.fn()],
}));
vi.mock("../src/features/agent-awareness/notificationPermissions", () => ({
  requestAgentNotificationPermission: {},
}));
vi.mock("../src/lib/runtime", () => ({
  runtime: { runPromise: vi.fn(async () => ({ type: "denied", canAskAgain: false })) },
}));
// Route verification takes the pairing group's relay list (penPairingServices, L2-A-wire); like loadPenRelays below.
vi.mock("../src/connection/penPairingServices", () => ({
  penPairingServices: () => ({ loadPairingRelays: async () => [] }),
}));
vi.mock("../src/connection/penRelays", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/connection/penRelays")>()),
  loadPenRelays: async () => [],
  decodeMobilePenPairQr: (payload: string) => ({
    nodeId: "machine-fixture",
    direct: [payload.endsWith("second") ? "192.168.1.20:47021" : "192.168.1.10:47021"],
    secret: new Uint8Array(32),
  }),
}));

vi.mock("react-native", () => ({
  ActivityIndicator: () => <span data-testid="spinner">Loading</span>,
  AppState: {
    addEventListener: (_event: string, listener: (state: string) => void) => {
      harness.appStateListeners.add(listener);
      return { remove: () => harness.appStateListeners.delete(listener) };
    },
  },
  BackHandler: {
    addEventListener: (_event: string, listener: () => boolean) => {
      harness.backHandlers.add(listener);
      return { remove: () => harness.backHandlers.delete(listener) };
    },
  },
  View: Children,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
  Linking: { openSettings: (...args: unknown[]) => harness.openSettings(...args) },
  Keyboard: { dismiss: () => harness.dismissKeyboard() },
  Platform: { OS: "ios" },
  StyleSheet: { absoluteFill: {} },
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: Children,
}));
vi.mock("react-native-svg", () => ({
  default: Children,
  Defs: Children,
  RadialGradient: Children,
  Rect: () => null,
  Stop: () => null,
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
// Like the library: the context is undefined outside a navigator header, and the hook then throws.
vi.mock("@react-navigation/elements", async () => {
  const { createContext, use } = await import("react");
  const HeaderHeightContext = createContext<number | undefined>(undefined);
  return {
    HeaderHeightContext,
    useHeaderHeight: () => {
      const height = use(HeaderHeightContext);
      if (height === undefined) {
        throw new Error(
          "Couldn't find the header height. Are you inside a screen in a navigator with a header?",
        );
      }
      return height;
    },
  };
});
vi.mock("@react-navigation/native", () => ({
  StackActions: { replace: vi.fn() },
  useIsFocused: () => true,
  useNavigation: () => ({
    canGoBack: () => true,
    goBack: vi.fn(),
    dispatch: vi.fn(),
    setOptions: harness.setOptions,
    addListener: (
      event: string,
      listener: (evt: { preventDefault: () => void; data: { action: unknown } }) => void,
    ) => {
      if (event === "beforeRemove") harness.beforeRemoveListeners.add(listener);
      return () => {
        if (event === "beforeRemove") harness.beforeRemoveListeners.delete(listener);
      };
    },
  }),
  useRoute: () => ({ name: "ConnectionsNew" }),
}));
vi.mock("@effect/atom-react", async () => {
  const { appAtomRegistry } = await import("../src/state/atom-registry");
  return {
    useAtomValue: (atom: Parameters<typeof appAtomRegistry.get>[0]) => appAtomRegistry.get(atom),
  };
});
vi.mock("expo-camera", () => ({
  CameraView: (props: {
    onBarcodeScanned?: (result: { data: string }) => void;
    enableTorch?: boolean;
  }) => {
    harness.onBarcodeScanned = props.onBarcodeScanned ?? null;
    harness.torch = props.enableTorch;
    return null;
  },
  useCameraPermissions: () => [
    harness.cameraPermission,
    harness.requestCameraPermission,
    harness.getCameraPermission,
  ],
}));
vi.mock("expo-haptics", () => ({
  notificationAsync: harness.haptic,
  NotificationFeedbackType: { Success: "success", Error: "error" },
}));
vi.mock("../src/features/qr-approval/QrApprovalSheet", () => ({
  QrApprovalSheet: ({ onClose }: { onClose: () => void }) => (
    <button aria-label="Close approval" onClick={onClose}>QR approval</button>
  ),
}));
vi.mock("../src/components/ui/ListRow", () => ({ ListRow: () => null }));
vi.mock("../src/components/ui/Dialog", () => ({ alert: harness.alert, confirm: harness.confirm }));
vi.mock("../src/components/ui/ScreenScrollView", async () => {
  const { useImperativeHandle } = await import("react");
  return {
    ScreenScrollView: ({
      children,
      ref,
      ...props
    }: {
      children?: ReactNode;
      ref?: import("react").Ref<{
        scrollTo: (opts: { y: number; animated?: boolean }) => void;
        scrollToEnd: (opts?: { animated?: boolean }) => void;
      }>;
    }) => {
      harness.scrollProps = props;
      useImperativeHandle(ref, () => ({
        scrollTo: harness.scrollTo,
        scrollToEnd: harness.scrollToEnd,
      }));
      return <>{children}</>;
    },
  };
});
vi.mock("../src/components/ui/AppText", () => ({
  AppText: Children,
  AppTextInput: (props: {
    accessibilityLabel?: string;
    placeholder?: string;
    value?: string;
    maxLength?: number;
    onChangeText?: (value: string) => void;
    onSubmitEditing?: () => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel ?? props.placeholder}
      placeholder={props.placeholder}
      value={props.value ?? ""}
      maxLength={props.maxLength}
      onInput={(event) => props.onChangeText?.(event.currentTarget.value)}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
        if (event.key === "Enter") props.onSubmitEditing?.();
      }}
    />
  ),
}));
vi.mock("../src/components/ui/FrostedCutout", () => ({ FrostedCutout: () => null }));
vi.mock("../src/components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../src/lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../src/features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("../src/features/settings/components/SettingsScreen", () => ({
  SettingsScreen: ({
    children,
    actions,
  }: {
    children?: ReactNode;
    actions: ReadonlyArray<{
      icon: string;
      onPress: () => void;
      disabled: boolean;
      loading: boolean;
    }>;
  }) => (
    <>
      {children}
      {actions.map((action) => (
        <button
          key={action.icon}
          aria-label="Submit"
          disabled={action.disabled}
          onClick={action.onPress}
        >
          {action.loading ? "Connecting" : "Connect"}
        </button>
      ))}
    </>
  ),
}));
vi.mock("../src/features/settings/settings-navigation", () => ({ leaveSettingsPage: harness.leave }));
vi.mock("../src/features/workspace/workspace-selection-store", () => ({ workspaceHasColumns: () => false }));
vi.mock("../src/features/connection/useConnectionController", () => ({
  useConnectionController: () => ({
    connectPairingUrl: harness.connect,
    removeEnvironment: harness.remove,
  }),
}));
vi.mock("../src/features/connection/useStoredHubEnvironment", () => ({
  useStoredHubEnvironment: () => ({
    loaded: true,
    storedHubId: "old-hub",
    error: null,
    rememberHubEnvironment: harness.remember,
  }),
}));
vi.mock("../src/state/workspace", () => ({
  useConnectionsReady: () => true,
  useWorkspaceEnvironments: () => [{ environmentId: "old-hub", environmentLabel: "Old hub" }],
  useWorkspaceConnectionState: () => ({ connectionState: "connected", connectionError: null }),
}));
vi.mock("../src/state/presentation", () => ({ environmentPresentations: {} }));
vi.mock("../src/state/session", () => ({ environmentSession: {} }));
vi.mock("../src/state/server", () => ({ serverEnvironment: {} }));
vi.mock("../src/state/remote-environment-projections", () => ({
  createRemoteEnvironmentProjectionAtoms: () => ({}),
}));
vi.mock("../src/connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      networkStatusValueAtom: Atom.make("online"),
      catalogValueAtom: Atom.make({ isReady: true, entries: new Map() }).pipe(Atom.keepAlive),
    },
  };
});
vi.mock("../src/connection/penPairingPlatform", () => ({
  PenPairingBusyError: MockPenPairingBusyError,
  createMobilePenPairing: (...args: unknown[]) => harness.createMobilePenPairing(...args),
  getMobilePenMachines: () => harness.getMobilePenMachines(),
  subscribePenNetworkPath: vi.fn(() => () => undefined),
}));
vi.mock("../src/connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: vi.fn(),
}));

import { ConnectionsNewRouteScreen } from "../src/features/connection/ConnectionsNewRouteScreen";
import { HeaderHeightContext } from "@react-navigation/elements";
import {
  setPendingConnectionError,
  useRemoteConnections,
} from "../src/state/use-remote-environment-registry";

type Params = NonNullable<Parameters<typeof ConnectionsNewRouteScreen>[0]["route"]["params"]>;
type Result = AsyncResult.AsyncResult<EnvironmentId, Error>;
const failure = (message: string): Result => AsyncResult.failure(Cause.fail(new Error(message)));

function setup(params: Params = { intent: "change-hub" }, dev = false, appVariant = "production") {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("__DEV__", dev);
  vi.clearAllMocks();
  harness.connect.mockReset().mockResolvedValue(failure("Pairing code expired."));
  harness.remember.mockReset().mockResolvedValue(undefined);
  harness.remove.mockReset().mockResolvedValue(AsyncResult.success(undefined));
  harness.cameraPermission = null;
  harness.onBarcodeScanned = null;
  harness.torch = undefined;
  harness.scrollProps = null;
  harness.headerHeight = undefined;
  harness.clipboardText = "";
  harness.clipboardRead = null;
  harness.clipboardHasText = null;
  harness.isDevice = true;
  harness.appVariant = appVariant;
  harness.notificationStatus = "enabled";
  harness.appStateListeners.clear();
  harness.backHandlers.clear();
  harness.beforeRemoveListeners.clear();
  harness.penMachinesList.mockReset().mockResolvedValue([]);
  harness.recoverMachineIdentities.mockReset().mockResolvedValue([]);
  harness.revalidateMachineIdentity.mockReset().mockResolvedValue("pending");
  harness.getMobilePenMachines.mockReset().mockResolvedValue({
    list: harness.penMachinesList,
    listPendingNodeIds: async () => [],
    load: vi.fn(),
    completeMachineIdentity: vi.fn(),
    noteMachineSession: vi.fn(),
    recoverMachineIdentities: harness.recoverMachineIdentities,
    revalidateMachineIdentity: harness.revalidateMachineIdentity,
  });
  harness.createMobilePenPairing.mockReset();
  setPendingConnectionError("Could not send the message.");
  const container = document.createElement("div");
  const root = createRoot(container);
  let globalError: string | null = null;
  let clearPairingUrl = () => {};
  function ErrorProbe() {
    "use no memo"; // The probe observes the registry again on every explicit test rerender.
    const { connectionError, onChangeConnectionPairingUrl } = useRemoteConnections();
    useEffect(() => {
      globalError = connectionError;
      clearPairingUrl = () => onChangeConnectionPairingUrl("");
    }, [connectionError, onChangeConnectionPairingUrl]);
    return null;
  }
  function Screen({ params: nextParams, headerHeight }: { params: Params; headerHeight: number | undefined }) {
    "use no memo";
    const screen = (
      <>
        <ErrorProbe />
        <ConnectionsNewRouteScreen route={{ params: nextParams }} />
      </>
    );
    // The iOS Pair form sheet renders without a header height context; a pushed screen has one.
    return headerHeight === undefined ? (
      screen
    ) : (
      <HeaderHeightContext value={headerHeight}>{screen}</HeaderHeightContext>
    );
  }
  function rerender(nextParams = params) {
    act(() => root.render(<Screen params={nextParams} headerHeight={harness.headerHeight} />));
  }
  rerender();
  if (!container.querySelector("input")) {
    const advanced = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "Advanced",
    );
    act(() => advanced?.click());
  }
  return {
    container,
    rerender,
    get globalError() {
      return globalError;
    },
    edit(label: string, value: string) {
      const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      if (!input) throw new Error(`Missing ${label} input`);
      act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
          input,
          value,
        );
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    },
    async submit() {
      await act(async () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Submit"]')?.click(),
      );
    },
    async press(label: string) {
      const target = container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
      if (!target) throw new Error(`Missing ${label} button`);
      await act(async () => target.click());
    },
    unmount() {
      act(() => root.render(<ErrorProbe />));
    },
    async pressReturn(label: string) {
      const input = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      if (!input) throw new Error(`Missing ${label} input`);
      await act(async () => {
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
        await Promise.resolve();
      });
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
      clearPairingUrl();
      setPendingConnectionError(null);
      vi.unstubAllGlobals();
    },
  };
}

export { MockPenPairingBusyError, failure, harness, setup, type Result };
