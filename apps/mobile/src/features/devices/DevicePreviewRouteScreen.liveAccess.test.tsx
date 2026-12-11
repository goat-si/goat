// @vitest-environment jsdom
// The paired host's remote live access on its devices (owner 2026-12-09): off never opens the device stream, view
// keeps it with touches and device buttons off, control (the default) and older hosts change nothing.
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  access: { status: "loading" } as Record<string, unknown>,
  enabled: [] as boolean[],
  connect: null as null | ((connected: boolean) => Promise<void>),
  menuItems: [] as ReadonlyArray<{ readonly id: string; readonly disabled?: boolean }>,
}));

vi.mock("react-native", () => ({
  StatusBar: () => null,
  View: (props: { children?: ReactNode; testID?: string; pointerEvents?: string }) => (
    <div data-testid={props.testID} data-pointer-events={props.pointerEvents}>
      {props.children}
    </div>
  ),
  Pressable: (props: { children?: ReactNode; accessibilityLabel?: string; onPress?: () => void }) => (
    <button type="button" aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain, reduceMotion: () => chain };
  return {
    default: { View: (props: { children?: ReactNode }) => <div>{props.children}</div> },
    FadeIn: chain,
    FadeOut: chain,
    ReduceMotion: { System: "system" },
  };
});
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("expo-sensors", () => ({
  Accelerometer: { setUpdateInterval: vi.fn(), addListener: () => ({ remove: vi.fn() }) },
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ goBack: vi.fn() }),
}));
vi.mock("@goat2/client-runtime/state/device", () => ({
  deviceToolVersionLabels: () => [],
  deviceToolUpdateOwnership: "",
  deviceToolUpdatePolicy: () => "",
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (source: string) => source }));
vi.mock("../../components/ui/SheetHeader", () => ({ SheetCloseButton: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => <span data-testid={props.testID}>{props.children}</span>,
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: (props: { accessibilityLabel: string; disabled?: boolean }) => (
    <button type="button" aria-label={props.accessibilityLabel} disabled={props.disabled} />
  ),
}));
vi.mock("../../components/ui/Menu", () => ({ Menu: (props: { children?: ReactNode }) => <div>{props.children}</div> }));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/headerMenu.android", () => ({
  androidHeaderMenuActions: (items: ReadonlyArray<{ readonly id: string; readonly disabled?: boolean }>) => {
    mocks.menuItems = items;
    return [];
  },
  findHeaderMenuAction: () => undefined,
}));
vi.mock("../../lib/appState", () => ({ useAppForeground: () => true }));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("../../lib/reserved-regions", () => ({ deriveBottomControlInsets: () => ({ left: 0, right: 0 }) }));
vi.mock("../../native/native-layout-metrics", () => ({ useNativeColumnLayoutMetrics: () => ({}) }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "viewer" }));
vi.mock("../../state/device", () => ({
  deviceEnvironment: { list: {}, shutdown: {}, state: () => ({}) },
  useDeviceHubAccess: () => ({ access: { httpBase: "http://hub" }, error: null, refresh: vi.fn() }),
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: { hosts: [], hostStatuses: {} }, error: null, refresh: vi.fn() }),
}));
vi.mock("../../state/session", () => ({ usePreparedConnection: () => Option.none() }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../settings/remoteLiveAccess/useRemoteLiveAccess", () => ({
  useRemoteLiveAccess: (_environmentId: unknown, enabled: boolean) => {
    mocks.enabled.push(enabled);
    return mocks.access;
  },
}));
vi.mock("./DeviceStreamWebView", () => ({
  DeviceStreamWebView: (props: { onInputConnected: (connected: boolean) => Promise<void> }) => {
    mocks.connect = props.onInputConnected;
    return <div data-testid="device-stream" />;
  },
}));
vi.mock("./PhysicalIosDevicePreview", () => ({ PhysicalIosDevicePreview: () => null }));
vi.mock("./shakeDetector", () => ({ createShakeDetector: () => () => false }));
vi.mock("./threadDevicePreviews", () => {
  const preview = {
    key: "local:pixel",
    name: "Pixel 9",
    description: "Android 16",
    physical: false,
    session: { hostId: "local", deviceId: "pixel", platform: "android" },
    capabilities: { canRotate: false, canShutdown: true, canBack: true, supportsHubWebView: true, isPhysicalIos: false },
  };
  return { threadDevicePreviews: () => [preview], selectedThreadDevicePreview: () => preview };
});

import { DevicePreviewScreen } from "./DevicePreviewRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let unmount: (() => void) | null = null;
beforeEach(() => {
  mocks.access = { status: "loading" };
  mocks.enabled = [];
  mocks.connect = null;
  mocks.menuItems = [];
});
afterEach(() => {
  unmount?.();
  unmount = null;
});

async function render(threadId = "t-1") {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      <DevicePreviewScreen
        environmentId={EnvironmentId.make("env")}
        threadId={ThreadId.make(threadId)}
        onClose={() => {}}
        onMaximize={() => {}}
      />,
    ),
  );
  unmount = () => act(() => root.unmount());
  await act(async () => {
    await mocks.connect?.(true);
  });
  return container;
}

const supported = (devices: string) => ({
  status: "supported",
  access: { devices, desktop: "control", browser: "control" },
});
const home = (container: HTMLElement) => container.querySelector('[aria-label="Home"]') as HTMLButtonElement | null;
const shutdown = () => mocks.menuItems.find((item) => item.id === "shutdown");

describe("DevicePreviewScreen remote live access", () => {
  it("off never opens the device stream and says why", async () => {
    mocks.access = supported("off");
    const container = await render();
    expect(container.querySelector('[data-testid="device-stream"]')).toBeNull();
    expect(container.querySelector('[data-testid="device-live-access-off"]')?.textContent).toBe(
      "This machine does not share its phones and simulators with other devices.",
    );
    expect(shutdown()?.disabled).toBe(true);
  });

  it("view keeps the picture but turns touches and device buttons off", async () => {
    mocks.access = supported("view");
    const container = await render();
    const stream = container.querySelector('[data-testid="device-stream"]');
    expect(stream?.parentElement?.getAttribute("data-pointer-events")).toBe("none");
    expect(home(container)?.disabled).toBe(true);
    expect(shutdown()?.disabled).toBe(true);
    expect(container.querySelector('[data-testid="device-live-access-view-only"]')?.textContent).toBe(
      "View only. This machine lets other devices watch its phones and simulators but not control them.",
    );
  });

  it("control and an older host leave the device usable", async () => {
    for (const access of [supported("control"), { status: "outdated" }]) {
      mocks.access = access;
      const container = await render();
      expect(container.querySelector('[data-testid="device-stream"]')?.parentElement?.getAttribute("data-pointer-events")).toBe("auto");
      expect(home(container)?.disabled).toBe(false);
      expect(shutdown()?.disabled).toBe(false);
      expect(container.querySelector('[data-testid="device-live-access-view-only"]')).toBeNull();
      unmount?.();
      unmount = null;
    }
  });

  it("another machine's device follows that machine, never the paired host's setting", async () => {
    mocks.access = supported("off");
    const container = await render("goat2-remote:peer-studio:t-9");
    expect(mocks.enabled.every((enabled) => !enabled)).toBe(true);
    expect(container.querySelector('[data-testid="device-stream"]')).not.toBeNull();
  });
});
