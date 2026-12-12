import type { ReactNode } from "react";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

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

it("routes a scanned Pen QR through createMobilePenPairing, shows PairingView states, awaits identified(), and refreshes paired machines", async () => {
  using screen = setup();
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

  let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
  const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>();
  const identifiedDeferred = Promise.withResolvers<"completed">();
  const pairFn = vi.fn(() => pairDeferred.promise);
  const identifiedFn = vi.fn(() => identifiedDeferred.promise);

  harness.createMobilePenPairing.mockImplementationOnce(
    async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
      emitView = show;
      return { pair: pairFn, identified: identifiedFn };
    },
  );

  screen.rerender({ intent: "hub" });
  expect(harness.onBarcodeScanned).not.toBeNull();

  const penQr = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  await act(async () => {
    harness.onBarcodeScanned?.({ data: penQr });
    await Promise.resolve();
  });

  expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
  expect(pairFn).toHaveBeenCalledWith(penQr);
  expect(harness.connect).not.toHaveBeenCalled();

  act(() => emitView?.({ tag: "dialling", replacing: false }));
  expect(screen.container.textContent).toContain("Connecting to machine…");

  act(() => emitView?.({ tag: "requesting" }));
  expect(screen.container.textContent).toContain("Sending pairing request…");

  act(() => emitView?.({ tag: "code", code: "482917" }));
  expect(screen.container.textContent).toContain("482 917");

  screen.edit("Enter 6-digit code to verify", "482917");
  expect(screen.container.textContent).toContain("Codes match. Approve on GOAT Desktop.");

  harness.penMachinesList.mockResolvedValueOnce([
    {
      nodeId: "node-paired-11111111111111",
      noisePub: "pub1",
      relays: ["wss://relay.example"],
      phoneKeyRef: "goat.pen.key.1",
      pairedAt: 1_700_000_000_000,
    },
  ]);
  await act(async () => {
    emitView?.({ tag: "paired", deviceId: null });
    pairDeferred.resolve({ tag: "paired", deviceId: null });
    await pairDeferred.promise;
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain("Machine paired");
  expect(screen.container.textContent).toContain("Finishing machine setup…");

  harness.penMachinesList.mockResolvedValueOnce([
    {
      nodeId: "node-paired-11111111111111",
      noisePub: "pub1",
      relays: ["wss://relay.example"],
      phoneKeyRef: "goat.pen.key.1",
      pairedAt: 1_700_000_000_000,
      environmentId: "env-1",
      label: "Studio Mac",
    },
  ]);
  await act(async () => {
    identifiedDeferred.resolve("completed");
    await identifiedDeferred.promise;
    await Promise.resolve();
  });

  expect(identifiedFn).toHaveBeenCalledOnce();
  expect(screen.container.textContent).toContain("Ready to connect");
  expect(screen.container.textContent).toContain("Studio Mac");
});

it("displays a calm busy message when PenPairingBusyError is thrown", async () => {
  using screen = setup();
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => {
      throw new MockPenPairingBusyError();
    }),
    identified: vi.fn(async () => undefined),
  });

  await act(async () => {
    screen.edit("Address", "goat2://pair?pen=busyTestPayload_123");
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain("already in progress");
  expect(harness.connect).not.toHaveBeenCalled();
});

it("shows refused and not-paired reasons and lets the user scan again", async () => {
  using screen = setup();
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "refused" as const, reason: "declined" })),
    identified: vi.fn(async () => undefined),
  });

  screen.rerender({ intent: "hub" });
  await act(async () => {
    harness.onBarcodeScanned?.({ data: "goat2://pair?pen=declinedPayload_123" });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain("Pairing was declined on the machine.");
  const scanAgain = Array.from(screen.container.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("Scan again"),
  );
  expect(scanAgain).toBeDefined();
  act(() => scanAgain?.click());
  expect(screen.container.textContent).not.toContain("Pairing was declined on the machine.");

  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "not-paired" as const, reason: "could not reach the server for pairing" })),
    identified: vi.fn(async () => undefined),
  });

  await act(async () => {
    harness.onBarcodeScanned?.({ data: "goat2://pair?pen=unreachablePayload_123" });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain(
    "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.",
  );
});

it("still triggers Pen pairing for legacy goat:// QR scans and pasted Pen links", async () => {
  using screen = setup();
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

  const scanPairFn = vi.fn(async () => ({ tag: "not-paired" as const, reason: "timed out" }));
  const pastePairFn = vi.fn(async () => ({ tag: "not-paired" as const, reason: "timed out" }));
  harness.createMobilePenPairing
    .mockResolvedValueOnce({ pair: scanPairFn, identified: vi.fn(async () => undefined) })
    .mockResolvedValueOnce({ pair: pastePairFn, identified: vi.fn(async () => undefined) });

  screen.rerender({ intent: "hub" });
  const legacyScanQr = "goat://pair?pen=legacyScanPayload_123";
  await act(async () => {
    harness.onBarcodeScanned?.({ data: legacyScanQr });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(scanPairFn).toHaveBeenCalledWith(legacyScanQr);
  expect(harness.connect).not.toHaveBeenCalled();

  const legacyPasteQr = "goat://pair?pen=legacyPastePayload_456";
  await act(async () => {
    screen.edit("Pen link", legacyPasteQr);
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(pastePairFn).toHaveBeenCalledWith(legacyPasteQr);
  expect(harness.connect).not.toHaveBeenCalled();
});

it("renders paired machines from getMobilePenMachines and retries identity recovery", async () => {
  using screen = setup();
  harness.penMachinesList.mockResolvedValue([
    {
      nodeId: "node-pending-9999999999999",
      noisePub: "pub-pending",
      relays: ["wss://relay.example"],
      phoneKeyRef: "goat.pen.key.pending",
      pairedAt: 1_700_000_000_000,
    },
  ]);

  await act(async () => {
    screen.rerender({ intent: "add-server" });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain("node-pending-9999999999999");
  expect(screen.container.textContent).toContain("Completing setup…");

  harness.penMachinesList.mockResolvedValue([
    {
      nodeId: "node-pending-9999999999999",
      noisePub: "pub-pending",
      relays: ["wss://relay.example"],
      phoneKeyRef: "goat.pen.key.pending",
      pairedAt: 1_700_000_000_000,
      environmentId: "env-recovered",
      label: "Recovered Mac",
    },
  ]);

  const retryButton = Array.from(screen.container.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("Retry"),
  );
  expect(retryButton).toBeDefined();

  await act(async () => {
    retryButton?.click();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(harness.recoverMachineIdentities).toHaveBeenCalledOnce();
  expect(screen.container.textContent).toContain("Recovered Mac");
  expect(screen.container.textContent).toContain("Paired");
});

it("handles getMobilePenMachines failures calmly without crashing", async () => {
  using screen = setup();
  harness.getMobilePenMachines.mockRejectedValue(new Error("Pen native module unavailable"));

  await act(async () => {
    screen.rerender({ intent: "hub" });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).toContain("Pen native module unavailable");
});

it("does not request camera permission on mount and requests it only when tapping to scan", async () => {
  harness.cameraPermission = { granted: false, status: "undetermined", canAskAgain: true };
  harness.requestCameraPermission.mockClear();
  using screen = setup({ intent: "hub" });
  expect(harness.requestCameraPermission).not.toHaveBeenCalled();

  const scanButton = screen.container.querySelector<HTMLButtonElement>(
    'button[aria-label="Scan QR code"]',
  );
  expect(scanButton).not.toBeNull();
  await act(async () => {
    scanButton?.click();
    await Promise.resolve();
  });
  expect(harness.requestCameraPermission).toHaveBeenCalledOnce();
});

it("honors params.pen from goat2://pair?pen=<payload> in production, dials into the 6-digit SAS code card, and avoids duplicate dials on re-render", async () => {
  let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
  const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>();
  const pairFn = vi.fn(() => pairDeferred.promise);
  const identifiedFn = vi.fn(async () => "completed" as const);

  // Set up createMobilePenPairing before setup() mounts with params.pen so the deep-link effect dials immediately.
  using screen = setup({ intent: "add-server" }, false);
  harness.createMobilePenPairing.mockImplementationOnce(
    async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
      emitView = show;
      return { pair: pairFn, identified: identifiedFn };
    },
  );

  const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
  expect(pairFn).toHaveBeenCalledWith(`goat2://pair?pen=${penToken}`);
  expect(harness.connect).not.toHaveBeenCalled();

  // Re-rendering with the same params must not trigger a duplicate dial.
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken });
    await Promise.resolve();
  });
  expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();

  // A duplicate OS delivery may carry a new delivery marker. While the first pairing is active,
  // the invite guard ignores it instead of cancelling the in-flight verification.
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken, linkDelivery: "1" });
    await Promise.resolve();
    await Promise.resolve();
  });
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken, linkDelivery: "2" });
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();

  act(() => emitView?.({ tag: "code", code: "619402" }));
  expect(screen.container.textContent).toContain("619 402");
});

it("dials params.pen from goat2-dev://pair?pen=<payload> as a dev link in the development build", async () => {
  const pairFn = vi.fn(() => Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>().promise);
  using screen = setup({ intent: "add-server" }, false, "development");
  harness.createMobilePenPairing.mockImplementationOnce(async () => ({ pair: pairFn, identified: vi.fn(async () => "completed" as const) }));

  // The router hands over only the payload; the link it came on was the development scheme.
  const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken });
    await Promise.resolve();
    await Promise.resolve();
  });

  expect(screen.container.textContent).not.toContain("Pairing failed");
  expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
  expect(pairFn).toHaveBeenCalledWith(`goat2-dev://pair?pen=${penToken}`);
});

it("shows a calm error without dialing when params.pen is malformed", async () => {
  using screen = setup({ intent: "add-server" }, false);
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: "not a valid pen payload!!" });
    await Promise.resolve();
  });

  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("Invalid pairing link");
});

it("handles the same malformed pen deep link again when a redelivery retargets the open form (#5790)", async () => {
  using screen = setup({ intent: "add-server" }, false);
  const params = { intent: "add-server" as const, pen: "not a valid pen payload!!" };
  await act(async () => {
    screen.rerender({ ...params, linkDelivery: "1" });
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Invalid pairing link");

  act(() => {
    Array.from(screen.container.querySelectorAll("button"))
      .find((el) => el.textContent === "Scan again")
      ?.click();
  });
  expect(screen.container.textContent).not.toContain("Invalid pairing link");

  await act(async () => {
    screen.rerender({ ...params, linkDelivery: "2" });
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Invalid pairing link");
});

it("shows the invalid-link error without dialing for an empty goat2://pair?pen= (#5673)", async () => {
  using screen = setup({ intent: "add-server" }, false);
  expect(screen.container.textContent).not.toContain("Invalid pairing link");

  // React Navigation hands over goat2://pair?pen= as { pen: "" }.
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: "" });
    await Promise.resolve();
  });

  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("Invalid pairing link. Scan the QR code again.");
});

const TAILSCALE_LINE =
  "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.";
const ALERTS_LINE = "Without an account, this phone gets alerts only while GOAT is open on it.";

it("says how to pair over Tailscale and that alerts need GOAT open without an account", () => {
  using screen = setup({ intent: "hub" });
  expect(screen.container.textContent).toContain(TAILSCALE_LINE);
  expect(screen.container.textContent).toContain(ALERTS_LINE);
});

const GOAT2_MANUAL_HINT =
  "This looks like a GOAT 2 computer. Address and code are for GOAT 1 hubs. To pair GOAT 2, open Settings › Machines › Pair a device on the computer, then scan its QR code or paste its pairing link below.";

it("tells a GOAT 2 computer's six-digit code or Pen address apart from a hub pairing code and dials nothing", async () => {
  using screen = setup();
  harness.connect.mockClear();
  screen.edit("Address", "100.101.102.103");
  screen.edit("Code", "482 913");
  await screen.submit();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain(GOAT2_MANUAL_HINT);

  screen.edit("Address", "100.101.102.103:47021");
  screen.edit("Code", "anything");
  await screen.submit();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain(GOAT2_MANUAL_HINT);

  // A GOAT 1 hub's opaque pairing code still dials.
  screen.edit("Address", "100.101.102.103:3773");
  screen.edit("Code", "pairing-token");
  await screen.submit();
  expect(harness.connect).toHaveBeenCalledTimes(1);
});

it("keeps the paired card when Connect resubmits the pasted Pen link whose invite was just used (#4774)", async () => {
  using screen = setup();
  const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
  const retryFn = vi.fn(async () => ({
    tag: "not-paired" as const,
    reason: "Can't reach the machine over Tailscale. Open Tailscale on this phone.",
  }));
  harness.createMobilePenPairing
    .mockResolvedValueOnce({ pair: pairFn, identified: vi.fn(async () => "completed" as const) })
    .mockResolvedValue({ pair: retryFn, identified: vi.fn(async () => undefined) });

  const link = "goat2://pair?pen=usedInvitePayload_4774";
  await act(async () => {
    screen.edit("Address", link);
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(pairFn).toHaveBeenCalledWith(link);
  expect(screen.container.textContent).toContain("Machine paired");

  await screen.submit();
  await act(async () => {
    await Promise.resolve();
  });

  expect(retryFn).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("Machine paired");
  expect(screen.container.textContent).not.toContain("Tailscale. Open Tailscale");
  expect(screen.container.textContent).not.toContain("Not paired");
});

it("does not dial the same Pen link twice while its pairing runs, and still retries it after a failure (#4774)", async () => {
  using screen = setup();
  let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
  const running = Promise.withResolvers<{ tag: "not-paired"; reason: string }>();
  const firstPair = vi.fn(() => running.promise);
  const retryPair = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
  harness.createMobilePenPairing
    .mockImplementationOnce(async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
      emitView = show;
      return { pair: firstPair, identified: vi.fn(async () => undefined) };
    })
    .mockResolvedValue({ pair: retryPair, identified: vi.fn(async () => "completed" as const) });

  const link = "goat2://pair?pen=runningInvitePayload_4774";
  await act(async () => {
    screen.edit("Pen link", link);
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(firstPair).toHaveBeenCalledOnce();
  act(() => emitView?.({ tag: "code", code: "482917" }));

  // The return key on the pasted link while its pairing runs: the code stays, nothing dials again.
  await screen.pressReturn("Pen link");
  expect(retryPair).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("482 917");
  expect(screen.container.textContent).not.toContain("already in progress");

  await act(async () => {
    running.resolve({ tag: "not-paired", reason: "timed out" });
    await running.promise;
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("timed out");

  // A failed attempt may be retried with the same link.
  await screen.pressReturn("Pen link");
  await act(async () => {
    await Promise.resolve();
  });
  expect(retryPair).toHaveBeenCalledWith(link);
  expect(screen.container.textContent).toContain("Machine paired");
});

it("renders PairingViewCard above PairingScanCard for goat2://pair?pen= deep links so the 6-digit code appears above the fold, and scrolls to top on pasted/invalid Pen links (#4812 P2)", async () => {
  let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
  const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>();

  using screen = setup({ intent: "add-server" }, false);
  harness.createMobilePenPairing.mockImplementationOnce(
    async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
      emitView = show;
      return { pair: vi.fn(() => pairDeferred.promise), identified: vi.fn(async () => "completed" as const) };
    },
  );

  const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: penToken });
    await Promise.resolve();
    await Promise.resolve();
  });
  act(() => emitView?.({ tag: "code", code: "619402" }));

  const text = screen.container.textContent ?? "";
  expect(text.indexOf("619 402")).toBeGreaterThanOrEqual(0);
  expect(text.indexOf("Scan QR code")).toBeGreaterThanOrEqual(0);
  expect(text.indexOf("619 402")).toBeLessThan(text.indexOf("Scan QR code"));

  // Submitting an invalid Pen link from Advanced dismisses the keyboard, scrolls to top, and shows the error above Scan QR code.
  harness.dismissKeyboard.mockClear();
  harness.scrollTo.mockClear();
  await act(async () => {
    screen.edit("Pen link", "not-a-pen-link");
  });
  await screen.pressReturn("Pen link");
  expect(harness.dismissKeyboard).toHaveBeenCalled();
  expect(harness.scrollTo).toHaveBeenCalledWith({ y: 0, animated: true });
  const errorText = screen.container.textContent ?? "";
  expect(errorText.indexOf("Pairing failed")).toBeGreaterThanOrEqual(0);
  expect(errorText.indexOf("Pairing failed")).toBeLessThan(errorText.indexOf("Scan QR code"));
});

it("renders simulator no-camera recovery with 1-tap Paste pairing link and never mounts CameraView", async () => {
  using screen = setup({ intent: "hub" }, false);
  const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
  harness.createMobilePenPairing.mockResolvedValue({
    pair: pairFn,
    identified: vi.fn(async () => "completed" as const),
    cancelActivePairing: vi.fn(async () => undefined),
    discardPending: vi.fn(async () => undefined),
  });
  harness.isDevice = false;
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
  harness.clipboardText = '  “goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-”  ';
  screen.rerender({ intent: "hub" });

  expect(harness.onBarcodeScanned).toBeNull();
  expect(screen.container.textContent).toContain("Camera unavailable on this device");

  const pasteButton = Array.from(screen.container.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Paste pairing link"),
  );
  expect(pasteButton).toBeDefined();
  await act(async () => {
    pasteButton?.click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(pairFn).toHaveBeenCalledWith("goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-");
});

const PASTED_PEN_LINK = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
const CLIPBOARD_UNREADABLE = "Could not read the clipboard. Paste the link manually under Advanced.";
const CLIPBOARD_NOT_PASTED =
  "GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced.";

function pasteButtonIn(container: HTMLElement) {
  const button = Array.from(container.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Paste pairing link"),
  );
  if (!button) throw new Error("Missing Paste pairing link button");
  return button;
}

it("accepts a pasted link however long the person takes to answer the iOS paste prompt (#5652)", async () => {
  vi.useFakeTimers();
  try {
    using screen = setup({ intent: "hub" }, false);
    const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
    harness.createMobilePenPairing.mockResolvedValue({
      pair: pairFn,
      identified: vi.fn(async () => "completed" as const),
    });
    // iOS holds UIPasteboard reads until the person answers "Allow Paste".
    const prompt = Promise.withResolvers<string>();
    harness.clipboardRead = () => prompt.promise;
    harness.clipboardHasText = true;

    await act(async () => {
      pasteButtonIn(screen.container).click();
      await vi.advanceTimersByTimeAsync(9_000);
    });
    expect(screen.container.textContent).not.toContain(CLIPBOARD_UNREADABLE);

    await act(async () => {
      prompt.resolve(PASTED_PEN_LINK);
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(pairFn).toHaveBeenCalledWith(PASTED_PEN_LINK);
    expect(screen.container.textContent).not.toContain("Pairing failed");
  } finally {
    vi.useRealTimers();
  }
});

it("says no link was pasted, not that the clipboard is empty, when iOS returns no text for a clipboard that has some (#5652)", async () => {
  using screen = setup({ intent: "hub" }, false);
  // "Don't Allow Paste" (or a clipboard without plain text) reads as "" although hasStrings is true.
  harness.clipboardText = "";
  harness.clipboardHasText = true;
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
  });
  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain(CLIPBOARD_NOT_PASTED);
  expect(screen.container.textContent).not.toContain("Clipboard is empty");

  // A clipboard that really is empty still says so.
  harness.clipboardHasText = false;
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Clipboard is empty");
});

it("clears a pasted pairing link from the clipboard once it paired, and only then (#5667)", async () => {
  using screen = setup({ intent: "hub" }, false);
  const pasted = '  “goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-”  ';
  harness.clipboardText = pasted;
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "refused" as const, reason: "declined" })),
    identified: vi.fn(async () => undefined),
  });
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Pairing refused");
  expect(harness.clearConsumedPairingLink).not.toHaveBeenCalled();

  act(() => {
    Array.from(screen.container.querySelectorAll("button"))
      .find((el) => el.textContent === "Scan again")
      ?.click();
  });
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" })),
    identified: vi.fn(async () => "completed" as const),
  });
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Machine paired");
  // The text exactly as read, so the native side can tell it is still what the clipboard holds.
  expect(harness.clearConsumedPairingLink).toHaveBeenCalledExactlyOnceWith(pasted);
});

it("leaves the clipboard alone when a scanned QR pairs (#5667)", async () => {
  using screen = setup({ intent: "hub" }, false);
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
  harness.clipboardText = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" })),
    identified: vi.fn(async () => "completed" as const),
  });
  screen.rerender({ intent: "hub" });
  await act(async () => {
    harness.onBarcodeScanned?.({ data: harness.clipboardText });
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Machine paired");
  expect(harness.clearConsumedPairingLink).not.toHaveBeenCalled();
});

it("rejects wrong-channel goat2-dev:// links on a production build and non-GOAT QRs before dialing", async () => {
  using screen = setup({ intent: "hub" }, false);
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
  harness.appVariant = "production";
  screen.rerender({ intent: "hub" });

  await act(async () => {
    harness.onBarcodeScanned?.({ data: "goat2-dev://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-" });
    await Promise.resolve();
  });
  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("GOAT 2 Dev");

  // Non-GOAT Wi-Fi QR is rejected without calling hub connect.
  harness.clipboardText = "WIFI:S:HomeNet;T:WPA;P:secret;;";
  const pasteButton = Array.from(screen.container.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Paste pairing link"),
  );
  await act(async () => {
    pasteButton?.click();
    await Promise.resolve();
  });
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("Not a GOAT pairing code");

  // Bare 6-digit SAS code pasted into clipboard explains the verification flow without dialing.
  harness.clipboardText = "482 917";
  await act(async () => {
    pasteButton?.click();
    await Promise.resolve();
  });
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("6-digit verification code");
});

it("shows inline denied camera recovery with Open Settings and refreshes permission on AppState active", async () => {
  using screen = setup({ intent: "hub" }, false);
  harness.cameraPermission = { granted: false, status: "denied", canAskAgain: false };
  screen.rerender({ intent: "hub" });

  expect(screen.container.textContent).toContain("Camera access is turned off");
  const openSettingsBtn = Array.from(screen.container.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Open Settings"),
  );
  expect(openSettingsBtn).toBeDefined();
  act(() => openSettingsBtn?.click());
  expect(harness.openSettings).toHaveBeenCalledOnce();

  harness.getCameraPermission.mockClear();
  await act(async () => {
    for (const listener of harness.appStateListeners) listener("active");
    await Promise.resolve();
  });
  expect(harness.getCameraPermission).toHaveBeenCalledOnce();
});

it("prompts on beforeRemove during active Pen pairing and calls cancelActivePairing({ discardPending: true }) on confirm and unmount", async () => {
  using screen = setup({ intent: "hub" }, false);
  const cancelActivePairing = vi.fn(async () => undefined);
  const pairDeferred = Promise.withResolvers<{ tag: "superseded" }>();
  let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
  harness.createMobilePenPairing.mockImplementationOnce(
    async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
      emitView = show;
      return {
        pair: vi.fn(() => pairDeferred.promise),
        identified: vi.fn(async () => undefined),
        cancelActivePairing,
        discardPending: vi.fn(async () => undefined),
      };
    },
  );
  await act(async () => {
    screen.edit("Pen link", "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-");
    await Promise.resolve();
    await Promise.resolve();
  });
  act(() => emitView?.({ tag: "code", code: "482917" }));

  const preventDefault = vi.fn();
  await act(async () => {
    for (const listener of harness.beforeRemoveListeners) {
      listener({ preventDefault, data: { action: { type: "GO_BACK" } } });
    }
  });
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(harness.alert).toHaveBeenCalledWith(
    "Cancel pairing?",
    expect.stringContaining("verification code"),
    expect.any(Array),
  );

  // Confirming "Cancel pairing" calls cancelActivePairing({ discardPending: true }).
  const buttons = harness.alert.mock.calls.at(-1)?.[2] as Array<{ text: string; onPress?: () => void }>;
  const confirmCancel = buttons.find((btn) => btn.text === "Cancel pairing");
  await act(async () => {
    confirmCancel?.onPress?.();
    await Promise.resolve();
  });
  expect(cancelActivePairing).toHaveBeenCalledWith({ discardPending: true });
});

it("lights the QR code with the torch while scanning, and turns it off when the scan stops", async () => {
  using screen = setup();
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
  screen.rerender({ intent: "hub" });
  expect(harness.onBarcodeScanned).not.toBeNull();
  expect(harness.torch).toBe(false);
  const press = (label: string) =>
    act(() => screen.container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)?.click());
  press("Turn on flashlight");
  expect(harness.torch).toBe(true);
  press("Turn off flashlight");
  expect(harness.torch).toBe(false);
  press("Turn on flashlight");
  press("Cancel scan");
  expect(screen.container.querySelector('button[aria-label="Turn off flashlight"]')).toBeNull();
  await act(async () => {
    screen.container.querySelector<HTMLButtonElement>('button[aria-label="Scan QR code"]')?.click();
    await Promise.resolve();
  });
  expect(harness.torch).toBe(false);
});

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
