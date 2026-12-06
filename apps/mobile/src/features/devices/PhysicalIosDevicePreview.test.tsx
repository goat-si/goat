// @vitest-environment jsdom
import { createRef, type ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import * as Option from "effect/Option";
import { EnvironmentId, ThreadId, type DeviceServiceState } from "@goat/contracts";

const mocks = vi.hoisted(() => ({
  deviceState: null as DeviceServiceState | null,
  hubAccess: null as {
    readonly httpBase: string;
    readonly wsBase: string;
    readonly query?: Readonly<Record<string, string>>;
    readonly credentials: boolean;
  } | null,
  preparedHttpBaseUrl: "https://mac.local:4040",
  preparedBearerToken: "token-phys-ios" as string | null,
  lastMenuActions: [] as ReadonlyArray<{ readonly id: string; readonly title: string }>,
  streamWebViewCalls: [] as Array<{ readonly platform: string; readonly physical?: boolean }>,
  fetchMock: vi.fn(),
  reset() {
    this.deviceState = null;
    this.hubAccess = null;
    this.preparedHttpBaseUrl = "https://mac.local:4040";
    this.preparedBearerToken = "token-phys-ios";
    this.lastMenuActions = [];
    this.streamWebViewCalls = [];
    this.fetchMock.mockReset();
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  StatusBar: () => null,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Image: (props: { testID?: string; source?: { uri?: string } }) => (
    <img data-testid={props.testID} src={props.source?.uri} alt="" />
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    onPress?: (event: unknown) => void;
    onLayout?: (event: unknown) => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      onClick={() => {
        props.onLayout?.({ nativeEvent: { layout: { width: 200, height: 400 } } });
        props.onPress?.({ nativeEvent: { locationX: 100, locationY: 100 } });
      }}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  },
  FadeIn: { duration: () => ({ reduceMotion: () => ({}) }) },
  FadeOut: { duration: () => ({ reduceMotion: () => ({}) }) },
  ReduceMotion: { System: "system" },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ goBack: vi.fn() }),
}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("expo-sensors", () => ({
  Accelerometer: {
    setUpdateInterval: vi.fn(),
    addListener: () => ({ remove: vi.fn() }),
  },
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress?: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/SheetHeader", () => ({
  SheetCloseButton: () => null,
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: () => null,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    actions: ReadonlyArray<{ readonly id: string; readonly title: string }>;
    children?: ReactNode;
  }) => {
    mocks.lastMenuActions = props.actions;
    return <div data-testid="device-menu">{props.children}</div>;
  },
}));
vi.mock("../../components/ui/headerMenu.android", () => ({
  androidHeaderMenuActions: (items: ReadonlyArray<{ readonly id: string; readonly title: string }>) =>
    items.map((item) => ({ id: item.id, title: item.title })),
  findHeaderMenuAction: () => undefined,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("../../lib/appState", () => ({ useAppForeground: () => true }));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("../../lib/reserved-regions", () => ({
  deriveBottomControlInsets: () => ({ left: 0, right: 0 }),
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "viewer-1" }));
vi.mock("../../state/device", () => ({
  deviceEnvironment: {
    list: { name: "device.list" },
    shutdown: { name: "device.shutdown" },
    state: () => ({ name: "device.state" }),
  },
  useDeviceHubAccess: () => ({
    access: mocks.hubAccess,
    error: null,
    refresh: vi.fn(),
  }),
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: mocks.deviceState,
    error: null,
    refresh: vi.fn(),
  }),
}));
vi.mock("../../state/session", () => ({
  usePreparedConnection: () =>
    Option.some({
      httpBaseUrl: mocks.preparedHttpBaseUrl,
      httpAuthorization: mocks.preparedBearerToken
        ? { _tag: "Bearer", token: mocks.preparedBearerToken }
        : null,
    }),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success" })),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: {
      "--color-sheet-solid": "#000",
      "--color-icon": "#fff",
      "--color-foreground": "#fff",
      "--color-foreground-muted": "#999",
      "--color-secondary": "#222",
      "--color-secondary-foreground": "#fff",
      "--color-secondary-border": "#444",
    },
  }),
}));
vi.mock("./DeviceStreamWebView", () => ({
  DeviceStreamWebView: (props: { platform: string; physical?: boolean }) => {
    mocks.streamWebViewCalls.push({ platform: props.platform, physical: props.physical });
    return <div data-testid="device-stream-webview" data-physical={String(props.physical)} />;
  },
}));

import type { DeviceStreamRef } from "./DeviceStreamWebView";
import { DevicePreviewScreen } from "./DevicePreviewRouteScreen";
import {
  PhysicalIosDevicePreview,
  mapPhysicalIosTap,
  physicalIosActUrl,
  physicalIosScreenshotUrl,
} from "./PhysicalIosDevicePreview";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("PhysicalIosDevicePreview and multi-kind device routing (C-F02)", () => {
  const originalFetch = globalThis.fetch;

  beforeEach(() => {
    mocks.reset();
    globalThis.fetch = mocks.fetchMock as unknown as typeof fetch;
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
  });

  it("builds physical iOS screenshot/act URLs and maps normalized tap coordinates", () => {
    expect(
      physicalIosScreenshotUrl("https://host.local:4040/api/device-hub", "00008130-ABCD", {
        ticket: "t1",
      }),
    ).toBe("https://host.local:4040/api/device/physical-ios/00008130-ABCD/screenshot?ticket=t1");
    expect(physicalIosActUrl("https://host.local:4040/", "udid with space")).toBe(
      "https://host.local:4040/api/device/physical-ios/udid%20with%20space/act",
    );
    expect(mapPhysicalIosTap(50, 100, 200, 400)).toEqual({ x: 0.25, y: 0.25 });
    expect(mapPhysicalIosTap(-10, 999, 200, 400)).toEqual({ x: 0, y: 1 });
    expect(mapPhysicalIosTap(10, 10, 0, 400)).toBeNull();
  });

  it("polls physical iOS screenshot frames and posts PhysicalActionRequest payloads to /act", async () => {
    const pngBytes = new Uint8Array([137, 80, 78, 71]).buffer;
    mocks.fetchMock.mockImplementation(async (url: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        return new Response("{}", { status: 200 });
      }
      return new Response(pngBytes, {
        status: 200,
        headers: { "content-type": "image/png" },
      });
    });

    const ref = createRef<DeviceStreamRef>();
    const onInputConnected = vi.fn(async () => {});
    const container = document.createElement("div");
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <PhysicalIosDevicePreview
          ref={ref}
          httpBase="https://mac.local:4040"
          deviceId="00008130-001122334455"
          authToken="secret-token"
          credentials={false}
          background="#000"
          onInputConnected={onInputConnected}
        />,
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    const img = container.querySelector('[data-testid="physical-ios-device-image"]') as HTMLImageElement | null;
    expect(img?.getAttribute("src")).toBe("data:image/png;base64,iVBORw==");
    expect(onInputConnected).toHaveBeenCalledWith(true);

    // First click triggers layout + tap (100/200, 100/400) after state settles.
    const viewport = container.querySelector(
      '[data-testid="physical-ios-device-viewport"]',
    ) as HTMLButtonElement | null;
    await act(async () => {
      viewport?.click();
    });
    await act(async () => {
      viewport?.click();
      ref.current?.home();
      ref.current?.appSwitcher();
      await Promise.resolve();
    });

    const postCalls = mocks.fetchMock.mock.calls.filter(
      (call) => (call[1] as RequestInit | undefined)?.method === "POST",
    );
    expect(postCalls.map((call) => JSON.parse(String((call[1] as RequestInit).body)))).toEqual([
      { command: { type: "tap", x: 0.5, y: 0.25 } },
      { command: { type: "button", name: "home" } },
      { command: { type: "swipe", x1: 0.5, y1: 0.98, x2: 0.5, y2: 0.55, durationMs: 450 } },
    ]);
    expect(postCalls[0]?.[0]).toBe(
      "https://mac.local:4040/api/device/physical-ios/00008130-001122334455/act",
    );
    expect((postCalls[0]?.[1] as RequestInit).headers).toEqual({
      "content-type": "application/json",
      authorization: "Bearer secret-token",
    });

    act(() => root.unmount());
  });

  it("routes physical iOS to PhysicalIosDevicePreview and hides simulator-only Rotate/Shutdown/Back controls", async () => {
    mocks.fetchMock.mockResolvedValue(new Response("not found", { status: 404 }));
    const threadId = ThreadId.make("t-1");
    mocks.deviceState = {
      hosts: [
        {
          id: "local",
          kind: "local",
          label: "Local",
          platforms: [{ platform: "ios", available: true }],
          hubInstalled: true,
          agentDeviceInstalled: true,
        },
      ],
      hostStatus: "ready",
      hostStatuses: {},
      devices: [
        {
          hostId: "local",
          id: "00008130-PHYS",
          platform: "ios",
          name: "Jun iPhone",
          version: "iOS 18.4",
          booted: true,
          physical: true,
        },
      ],
      sessions: [
        {
          threadId,
          hostId: "local",
          deviceId: "00008130-PHYS",
          platform: "ios",
          openedAt: "2026-12-06T00:00:00Z",
        },
      ],
      onboardingCompleted: true,
      agentAccessEnabled: true,
      hubBasePath: "/api/device-hub",
      revision: 1,
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <DevicePreviewScreen
          environmentId={EnvironmentId.make("env-1")}
          threadId={threadId}
          onClose={vi.fn()}
        />,
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(container.querySelector('[data-testid="physical-ios-device-preview"]')).not.toBeNull();
    expect(mocks.streamWebViewCalls).toHaveLength(0);
    const menuIds = mocks.lastMenuActions.map((action) => action.id);
    expect(menuIds).not.toContain("rotate");
    expect(menuIds).not.toContain("shutdown");
    expect(menuIds).not.toContain("back");
    expect(menuIds).toContain("app-switcher");

    act(() => root.unmount());
  });

  it("routes Android physical devices to DeviceStreamWebView with Back enabled and Rotate/Shutdown hidden", async () => {
    const threadId = ThreadId.make("t-1");
    mocks.hubAccess = {
      httpBase: "https://mac.local:4040/api/device-hub",
      wsBase: "wss://mac.local:4040/api/device-hub",
      credentials: false,
    };
    mocks.deviceState = {
      hosts: [
        {
          id: "local",
          kind: "local",
          label: "Local",
          platforms: [{ platform: "android", available: true }],
          hubInstalled: true,
          agentDeviceInstalled: true,
        },
      ],
      hostStatus: "ready",
      hostStatuses: {},
      devices: [
        {
          hostId: "local",
          id: "R5CX999999",
          platform: "android",
          name: "Pixel 9 USB",
          version: "Android 16",
          booted: true,
          physical: true,
        },
      ],
      sessions: [
        {
          threadId,
          hostId: "local",
          deviceId: "R5CX999999",
          platform: "android",
          openedAt: "2026-12-06T00:00:00Z",
        },
      ],
      onboardingCompleted: true,
      agentAccessEnabled: true,
      hubBasePath: "/api/device-hub",
      revision: 1,
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <DevicePreviewScreen
          environmentId={EnvironmentId.make("env-1")}
          threadId={threadId}
          onClose={vi.fn()}
        />,
      );
    });

    expect(mocks.streamWebViewCalls).toEqual([{ platform: "android", physical: true }]);
    const menuIds = mocks.lastMenuActions.map((action) => action.id);
    expect(menuIds).toContain("back");
    expect(menuIds).not.toContain("rotate");
    expect(menuIds).not.toContain("shutdown");

    act(() => root.unmount());
  });
});
