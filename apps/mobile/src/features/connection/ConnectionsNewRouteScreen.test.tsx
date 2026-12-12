import type { ReactNode } from "react";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { registerPenPairingScreenTests } from "../../../test-support/ConnectionsNewRouteScreen.pen";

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
      confirm: vi.fn(),
      setOptions: vi.fn(),
      createMobilePenPairing: vi.fn(),
      getMobilePenMachines: vi.fn(),
      penMachinesList: vi.fn(),
      recoverMachineIdentities: vi.fn(),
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
      /** Overrides the clipboard read, e.g. with a promise that waits on the iOS paste prompt. */
      clipboardRead: null as (() => Promise<string>) | null,
      /** What hasStringAsync reports; defaults to whether clipboardText is non-empty. */
      clipboardHasText: null as boolean | null,
      isDevice: true,
      appVariant: "production" as string | undefined,
      notificationStatus: "enabled" as "checking" | "enabled" | "disabled" | "unsupported",
      appStateListeners: new Set<(state: string) => void>(),
      backHandlers: new Set<() => boolean>(),
      beforeRemoveListeners: new Set<(event: { preventDefault: () => void; data: { action: unknown } }) => void>(),
      openSettings: vi.fn(),
      clearConsumedPairingLink: vi.fn(async (_pasted: string) => true),
    },
  };
});

vi.mock("expo-clipboard", () => ({
  getStringAsync: vi.fn(() => harness.clipboardRead?.() ?? Promise.resolve(harness.clipboardText)),
  hasStringAsync: vi.fn(async () => harness.clipboardHasText ?? harness.clipboardText.length > 0),
}));
vi.mock("./consumedPairingClipboard", () => ({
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
vi.mock("../../lib/useNotificationPermissionStatus", () => ({
  useNotificationPermissionStatus: () => [harness.notificationStatus, vi.fn()],
}));
vi.mock("../agent-awareness/notificationPermissions", () => ({
  requestAgentNotificationPermission: {},
}));
vi.mock("../../lib/runtime", () => ({
  runtime: { runPromise: vi.fn(async () => ({ type: "denied", canAskAgain: false })) },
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
  // The react project compiles screens for iOS, inlining Platform.OS; Android paths are covered by unit tests.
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
  const { appAtomRegistry } = await import("../../state/atom-registry");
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
  notificationAsync: vi.fn(async () => {}),
  NotificationFeedbackType: { Success: "success", Error: "error" },
}));
vi.mock("../../components/ui/ListRow", () => ({ ListRow: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: harness.alert, confirm: harness.confirm }));
vi.mock("../../components/ui/ScreenScrollView", async () => {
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
vi.mock("../../components/ui/AppText", () => ({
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
        if (event.key === "Enter") props.onSubmitEditing?.();
      }}
    />
  ),
}));
vi.mock("../../components/ui/FrostedCutout", () => ({ FrostedCutout: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("../settings/components/SettingsScreen", () => ({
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
vi.mock("../settings/settings-navigation", () => ({ leaveSettingsPage: harness.leave }));
vi.mock("../workspace/workspace-selection-store", () => ({ workspaceHasColumns: () => false }));
vi.mock("./useConnectionController", () => ({
  useConnectionController: () => ({
    connectPairingUrl: harness.connect,
    removeEnvironment: harness.remove,
  }),
}));
vi.mock("./useStoredHubEnvironment", () => ({
  useStoredHubEnvironment: () => ({
    loaded: true,
    storedHubId: "old-hub",
    error: null,
    rememberHubEnvironment: harness.remember,
  }),
}));
vi.mock("../../state/workspace", () => ({
  useConnectionsReady: () => true,
  useWorkspaceEnvironments: () => [{ environmentId: "old-hub", environmentLabel: "Old hub" }],
  useWorkspaceConnectionState: () => ({ connectionState: "connected", connectionError: null }),
}));
vi.mock("../../state/presentation", () => ({ environmentPresentations: {} }));
vi.mock("../../state/session", () => ({ environmentSession: {} }));
vi.mock("../../state/server", () => ({ serverEnvironment: {} }));
vi.mock("../../state/remote-environment-projections", () => ({
  createRemoteEnvironmentProjectionAtoms: () => ({}),
}));
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      networkStatusValueAtom: Atom.make("online"),
      catalogValueAtom: Atom.make({ isReady: true, entries: new Map() }).pipe(Atom.keepAlive),
    },
  };
});
vi.mock("../../connection/penPairingPlatform", () => ({
  PenPairingBusyError: MockPenPairingBusyError,
  createMobilePenPairing: (...args: unknown[]) => harness.createMobilePenPairing(...args),
  getMobilePenMachines: () => harness.getMobilePenMachines(),
  subscribePenNetworkPath: vi.fn(() => () => undefined),
}));
vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: vi.fn(),
}));

import { ConnectionsNewRouteScreen } from "./ConnectionsNewRouteScreen";
import { HeaderHeightContext } from "@react-navigation/elements";
import {
  setPendingConnectionError,
  useRemoteConnections,
} from "../../state/use-remote-environment-registry";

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
  harness.getMobilePenMachines.mockReset().mockResolvedValue({
    list: harness.penMachinesList,
    listPendingNodeIds: async () => [],
    load: vi.fn(),
    completeMachineIdentity: vi.fn(),
    noteMachineSession: vi.fn(),
    recoverMachineIdentities: harness.recoverMachineIdentities,
  });
  harness.createMobilePenPairing.mockReset();
  setPendingConnectionError("Could not send the message.");
  const container = document.createElement("div");
  const root = createRoot(container);
  let globalError: string | null = null;
  let clearPairingUrl = () => {};
  function ErrorProbe() {
    const { connectionError, onChangeConnectionPairingUrl } = useRemoteConnections();
    useEffect(() => {
      globalError = connectionError;
      clearPairingUrl = () => onChangeConnectionPairingUrl("");
    }, [connectionError, onChangeConnectionPairingUrl]);
    return null;
  }
  function Screen({ params: nextParams }: { params: Params }) {
    const screen = (
      <>
        <ErrorProbe />
        <ConnectionsNewRouteScreen route={{ params: nextParams }} />
      </>
    );
    // The iOS Pair form sheet renders without a header height context; a pushed screen has one.
    return harness.headerHeight === undefined ? (
      screen
    ) : (
      <HeaderHeightContext value={harness.headerHeight}>{screen}</HeaderHeightContext>
    );
  }
  function rerender(nextParams = params) {
    act(() => root.render(<Screen params={nextParams} />));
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

export type PenPairingScreenFixture = {
  readonly setup: typeof setup;
  readonly harness: typeof harness;
  readonly MockPenPairingBusyError: typeof MockPenPairingBusyError;
};

it("shows only its own failure and preserves another feature's error on edit and leave", async () => {
  using screen = setup();
  expect(screen.container.textContent).not.toContain("Could not send the message.");
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(screen.container.textContent).toContain("Pairing code expired.");
  expect(screen.container.textContent).toContain("Pairing code");
  screen.rerender();
  expect(screen.globalError).toBe("Could not send the message.");
  screen.edit("Code", "replacement-code");
  expect(screen.container.textContent).not.toContain("Pairing code expired.");
  screen.unmount();
  screen.rerender();
  expect(screen.globalError).toBe("Could not send the message.");
});

it.each(["failure", "success", "rejection", "unsupported"] as const)(
  "ignores an old %s after an edit and a newer submission",
  async (outcome) => {
    using screen = setup();
    const old = Promise.withResolvers<Result>();
    const current = Promise.withResolvers<Result>();
    harness.connect.mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise);
    screen.edit("Address", "https://first.invalid");
    await screen.submit();
    screen.edit("Address", "https://second.invalid");
    await screen.submit();
    expect(harness.connect).toHaveBeenCalledTimes(2);
    setPendingConnectionError("Git refresh failed.");
    screen.rerender();
    await act(async () => {
      if (outcome === "rejection") old.reject(new Error("Old rejection"));
      else
        old.resolve(
          outcome === "success"
            ? AsyncResult.success(EnvironmentId.make("stale-hub"))
            : outcome === "unsupported"
              ? AsyncResult.failure<EnvironmentId, Error>(
                  Cause.fail(
                    Object.assign(new Error("Old unsupported client"), { reason: "unsupported" }),
                  ),
                )
              : failure("Old failure"),
        );
      await old.promise.catch(() => {});
    });
    expect(screen.container.textContent).toContain("Connecting");
    expect(screen.container.textContent).not.toContain("Old failure");
    expect(screen.container.textContent).not.toContain("Old rejection");
    expect(harness.remember).not.toHaveBeenCalled();
    expect(harness.remove).not.toHaveBeenCalled();
    expect(harness.leave).not.toHaveBeenCalled();
    expect(harness.alert).not.toHaveBeenCalled();
    await act(async () => {
      current.resolve(failure("Current failure"));
      await current.promise;
    });
    expect(screen.container.textContent).toContain("Current failure");
    expect(screen.globalError).toBe("Git refresh failed.");
  },
);

it("ignores a result when a different dev pairing link replaces the route", async () => {
  using screen = setup({ pairingUrl: "https://first.invalid", autoConnect: "true" }, true);
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.rerender({ pairingUrl: "https://second.invalid", autoConnect: "true" });
  expect(harness.connect).toHaveBeenLastCalledWith("https://second.invalid", undefined);
  screen.rerender({ pairingUrl: "https://third.invalid" });
  await act(async () => {
    pending.resolve(failure("Replaced link failed"));
    await pending.promise;
  });
  expect(screen.container.textContent).not.toContain("Replaced link failed");
  expect(
    screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]')?.value,
  ).toBe("https://third.invalid");
  expect(harness.leave).not.toHaveBeenCalled();
});

it("keeps the old hub when a link replaces an open change-hub route", async () => {
  using screen = setup({ intent: "change-hub" }, true);
  const pairing = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pairing.promise);
  screen.rerender({ intent: "add-server", pairingUrl: "https://new.invalid", autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledWith("https://new.invalid", undefined);
  const newHub = EnvironmentId.make("new-hub");
  await act(async () => {
    pairing.resolve(AsyncResult.success(newHub));
    await pairing.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "add-server",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).toHaveBeenCalledOnce();
});

it("starts the replacement auto-connect for the same URL and ignores the previous completion", async () => {
  using screen = setup({ intent: "change-hub" }, true);
  const oldPairing = Promise.withResolvers<Result>();
  const newPairing = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(oldPairing.promise).mockReturnValueOnce(newPairing.promise);
  const pairingUrl = "https://same.invalid";
  screen.rerender({ intent: "change-hub", pairingUrl, autoConnect: "1" });
  screen.rerender({ intent: "add-server", pairingUrl, autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledTimes(2);
  screen.rerender({ intent: "add-server", pairingUrl, autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledTimes(2);
  await act(async () => {
    oldPairing.resolve(AsyncResult.success(EnvironmentId.make("stale-hub")));
    await oldPairing.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
  const newHub = EnvironmentId.make("new-hub");
  await act(async () => {
    newPairing.resolve(AsyncResult.success(newHub));
    await newPairing.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "add-server",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).toHaveBeenCalledOnce();
});

it("ignores a result for a route whose expected environment has changed", async () => {
  using screen = setup({ routeFor: EnvironmentId.make("first-hub") });
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  screen.rerender({ routeFor: EnvironmentId.make("second-hub") });
  await act(async () => {
    pending.resolve(AsyncResult.success(EnvironmentId.make("first-hub")));
    await pending.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("shows unsupported-client failures in their dialog without claiming the hub", async () => {
  using screen = setup();
  harness.connect.mockResolvedValueOnce(
    AsyncResult.failure(
      Cause.fail(Object.assign(new Error("Upgrade the client."), { reason: "unsupported" })),
    ),
  );
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(harness.alert).toHaveBeenCalledWith("Client not supported", "Upgrade the client.");
  expect(screen.container.textContent).not.toContain("Upgrade the client.");
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("ignores a pairing success after the form unmounts", async () => {
  using screen = setup();
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  screen.unmount();
  await act(async () => {
    pending.resolve(AsyncResult.success(EnvironmentId.make("new-hub")));
    await pending.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("forwards the expected environment identity and leaves the hub alone when pairing is denied", async () => {
  const expected = EnvironmentId.make("expected-hub");
  using screen = setup({ routeFor: expected });
  screen.edit("Address", "https://other.invalid");
  harness.connect.mockResolvedValueOnce(failure("Environment identity does not match."));
  await screen.submit();
  expect(harness.connect).toHaveBeenCalledWith("https://other.invalid", expected);
  expect(screen.container.textContent).toContain("Environment identity does not match.");
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it.each(["1", "true"])(
  "rejects production deep-link prefill and auto-pairing with %s",
  (autoConnect) => {
    using screen = setup({
      pairingUrl: "https://untrusted.invalid#token=example-code",
      autoConnect,
    });
    expect(
      screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]')?.value,
    ).toBe("");
    expect(
      screen.container.querySelector<HTMLInputElement>('input[aria-label="Code"]')?.value,
    ).toBe("");
    expect(harness.connect).not.toHaveBeenCalled();
  },
);

it("persists a newly paired hub before removing the old hub and leaving", async () => {
  using screen = setup();
  const remembered = Promise.withResolvers<void>();
  const newHub = EnvironmentId.make("new-hub");
  harness.connect.mockResolvedValueOnce(AsyncResult.success(newHub));
  harness.remember.mockReturnValueOnce(remembered.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(harness.remove).not.toHaveBeenCalled();
  await act(async () => {
    remembered.resolve();
    await remembered.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "change-hub",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).toHaveBeenCalledWith("old-hub");
  expect(harness.leave).toHaveBeenCalledOnce();
});

// P0-02.2 (GOAT 1 #3633): removing the old hub also removes machines reached only through it, with their drafts and
// unsent messages, so Change hub asks first and keeps the old hub when the person declines.
it("asks before removing an old hub that a machine is reached only through, and keeps it when declined", async () => {
  const { environmentCatalog } = await import("../../connection/catalog");
  const { appAtomRegistry } = await import("../../state/atom-registry");
  const { HubProxyConnectionProfile, HubProxyConnectionTarget, RelayConnectionTarget } = await import(
    "@goat2/client-runtime/connection"
  );
  const Option = await import("effect/Option");
  const oldHub = EnvironmentId.make("old-hub");
  const studio = EnvironmentId.make("studio");
  // The mocked catalog atom is a writable Atom.make; the real type only exposes reads.
  const catalogAtom = environmentCatalog.catalogValueAtom as never;
  const empty = appAtomRegistry.get(catalogAtom);
  appAtomRegistry.set(catalogAtom, {
    isReady: true,
    entries: new Map([
      [oldHub, { target: new RelayConnectionTarget({ environmentId: oldHub, label: "Old hub" }), profile: Option.none(), enabled: true }],
      [
        studio,
        {
          target: new HubProxyConnectionTarget({ environmentId: studio, label: "Studio", connectionId: "hub:old-hub:studio" }),
          profile: Option.some(
            new HubProxyConnectionProfile({
              connectionId: "hub:old-hub:studio",
              environmentId: studio,
              label: "Studio",
              hubEnvironmentId: oldHub,
              hubConnectionId: "primary",
              nodeId: "studio",
            }),
          ),
          enabled: true,
        },
      ],
    ]),
  } as never);
  harness.confirm.mockImplementationOnce((request: { onCancel?: () => void }) => request.onCancel?.());
  try {
    using screen = setup();
    harness.connect.mockResolvedValueOnce(AsyncResult.success(EnvironmentId.make("new-hub")));
    harness.remember.mockResolvedValueOnce(undefined);
    screen.edit("Address", "https://pairing.invalid");
    await screen.submit();
    await act(async () => {});
    expect(harness.confirm).toHaveBeenCalledOnce();
    const request = harness.confirm.mock.calls[0]?.[0] as { title: string; message: string; cancelText: string };
    expect(request.title).toBe("Remove Old hub?");
    expect(request.message).toContain("Studio is reached only through Old hub");
    expect(request.message).toContain("drafts and unsent messages");
    expect(request.cancelText).toBe("Keep Old hub");
    expect(harness.remove).not.toHaveBeenCalled();
    expect(harness.leave).toHaveBeenCalledOnce();
  } finally {
    appAtomRegistry.set(catalogAtom, empty as never);
  }
});

it("keeps the form open with a completion error when the old hub cannot be removed", async () => {
  using screen = setup();
  harness.connect.mockResolvedValueOnce(AsyncResult.success(EnvironmentId.make("new-hub")));
  harness.remove.mockResolvedValueOnce(failure("Hub removal failed"));
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(screen.container.textContent).toContain("couldn't remove Old hub");
  expect(harness.leave).not.toHaveBeenCalled();
});

it("fills both fields from a pasted pairing link and preserves code on address edits", () => {
  using screen = setup();
  screen.edit("Code", "manual-code");
  screen.edit("Address", "  http://100.82.53.91:3773/pair#token=test-pairing-code\n");
  const address = screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]');
  const code = screen.container.querySelector<HTMLInputElement>('input[aria-label="Code"]');
  expect(address?.value).toBe("http://100.82.53.91:3773");
  expect(code?.value).toBe("test-pairing-code");
  screen.edit("Code", "replacement-code");
  screen.edit("Address", "100.82.53.92:3773");
  expect(address?.value).toBe("100.82.53.92:3773");
  expect(code?.value).toBe("replacement-code");
});

registerPenPairingScreenTests({ setup, harness, MockPenPairingBusyError });

it("dismisses the keyboard on drag and clears the measured sheet header at the top", () => {
  using screen = setup();
  harness.headerHeight = 72;
  screen.rerender();
  expect(harness.scrollProps).toMatchObject({
    keyboardDismissMode: "on-drag",
    contentContainerStyle: expect.objectContaining({ paddingTop: 80 }),
  });
});

it("opens the iOS pairing sheet without a header height context and keeps the 64pt top inset", () => {
  using screen = setup();
  expect(screen.container.textContent).not.toContain("Couldn't find the header height");
  expect(harness.scrollProps).toMatchObject({
    contentContainerStyle: expect.objectContaining({ paddingTop: 64 }),
  });
});
