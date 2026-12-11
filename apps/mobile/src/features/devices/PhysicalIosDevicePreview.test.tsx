// @vitest-environment jsdom
import { createRef, type ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import * as Option from "effect/Option";
import { EnvironmentId, ThreadId, type DeviceServiceState } from "@goat2/contracts";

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
  penAwareFetchMock: vi.fn(),
  fetchMock: vi.fn(),
  reset() {
    this.deviceState = null;
    this.hubAccess = null;
    this.preparedHttpBaseUrl = "https://mac.local:4040";
    this.preparedBearerToken = "token-phys-ios";
    this.lastMenuActions = [];
    this.streamWebViewCalls = [];
    this.penAwareFetchMock.mockReset();
    this.fetchMock.mockReset();
  },
}));

vi.mock("../../connection/penHttpTunnel", () => ({
  penAwareFetch: (
    input: RequestInfo | URL,
    init: RequestInit | undefined,
    fallbackFetch: (url: string, init?: RequestInit) => Promise<Response>,
    options?: Record<string, unknown>,
  ) => {
    mocks.penAwareFetchMock(input, init, options);
    const url = String(input);
    if (url.includes("pen.invalid")) {
      return mocks.fetchMock(url, init);
    }
    return fallbackFetch(url, init);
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
// The paired host's remote live access has its own test (DevicePreviewRouteScreen.liveAccess.test.tsx).
vi.mock("../settings/remoteLiveAccess/useRemoteLiveAccess", () => ({
  useRemoteLiveAccess: () => ({ status: "loading" }),
}));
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
  encodeBytesToBase64,
  mapPhysicalIosTap,
  nextPhysicalIosRetryDelayMs,
  parsePhysicalIosImageDimensions,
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

  it.each(["http", "network"])("shows %s action failure, retains the screenshot, and clears on success", async (failure) => {
    const pngBytes = new Uint8Array([137, 80, 78, 71]).buffer;
    let fail = true;
    mocks.fetchMock.mockImplementation(async (_url: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        if (fail && failure === "network") throw new Error("network down");
        return new Response("", { status: fail ? 503 : 200 });
      }
      return new Response(pngBytes, { status: 200, headers: { "content-type": "image/png" } });
    });
    const ref = createRef<DeviceStreamRef>();
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(<PhysicalIosDevicePreview ref={ref} httpBase="https://mac.local:4040" deviceId="phone" authToken={null} credentials={false} background="#000" onInputConnected={vi.fn(async () => {})} />);
        await Promise.resolve();
        await Promise.resolve();
      });
      const image = container.querySelector('[data-testid="physical-ios-device-image"]');
      expect(image?.getAttribute("src")).toBe("data:image/png;base64,iVBORw==");
      await act(async () => { ref.current?.home(); await Promise.resolve(); });
      expect(container.querySelector('[data-testid="physical-ios-action-error"]')?.textContent).toContain("Could not send device action");
      expect(container.querySelector('[data-testid="physical-ios-device-image"]')?.getAttribute("src")).toBe(image?.getAttribute("src"));
      fail = false;
      await act(async () => { ref.current?.appSwitcher(); await Promise.resolve(); });
      expect(container.querySelector('[data-testid="physical-ios-action-error"]')).toBeNull();
    } finally {
      act(() => root.unmount());
    }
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

  it("accounts for resizeMode=contain letterboxing, parses PNG IHDR dimensions, and routes pen.invalid via penAwareFetch (R3B-P0-1, R3B-P1-1)", async () => {
    // Portrait 200x400 image inside 400x400 container -> rendered rect x=[100..300], width=200.
    expect(mapPhysicalIosTap(100, 200, 400, 400, 200, 400)).toEqual({ x: 0, y: 0.5 });
    expect(mapPhysicalIosTap(250, 200, 400, 400, 200, 400)).toEqual({ x: 0.75, y: 0.5 });
    // Landscape 400x200 image inside 400x400 container -> rendered rect y=[100..300], height=200.
    expect(mapPhysicalIosTap(200, 100, 400, 400, 400, 200)).toEqual({ x: 0.5, y: 0 });
    expect(nextPhysicalIosRetryDelayMs(1)).toBe(1_000);
    expect(nextPhysicalIosRetryDelayMs(2)).toBe(2_000);
    expect(nextPhysicalIosRetryDelayMs(3)).toBe(4_000);
    expect(nextPhysicalIosRetryDelayMs(4)).toBe(8_000);
    expect(nextPhysicalIosRetryDelayMs(5)).toBe(10_000);

    // Minimal valid 24-byte PNG header with IHDR 390x844.
    const ihdr = new Uint8Array(24);
    ihdr.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0);
    ihdr.set([0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52], 8);
    ihdr.set([0x00, 0x00, 0x01, 0x86, 0x00, 0x00, 0x03, 0x4c], 16);
    expect(parsePhysicalIosImageDimensions(ihdr)).toEqual({ width: 390, height: 844 });

    let rawGlobalCalls = 0;
    globalThis.fetch = (async () => {
      rawGlobalCalls += 1;
      throw new Error("raw fetch must not be used for pen.invalid");
    }) as typeof fetch;

    mocks.fetchMock.mockResolvedValueOnce(
      new Response(ihdr.buffer, { status: 200, headers: { "content-type": "image/png" } }),
    );

    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <PhysicalIosDevicePreview
          environmentId={EnvironmentId.make("env-pen")}
          httpBase="http://pen.invalid"
          deviceId="00008130-PEN"
          authToken="pen-tok"
          credentials={false}
          background="#000"
          onInputConnected={vi.fn(async () => {})}
        />,
      );
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(rawGlobalCalls).toBe(0);
    expect(mocks.penAwareFetchMock).toHaveBeenCalledWith(
      "http://pen.invalid/api/device/physical-ios/00008130-PEN/screenshot",
      expect.objectContaining({ method: "GET" }),
      expect.objectContaining({ environmentId: "env-pen", timeoutMs: 10_000 }),
    );

    act(() => root.unmount());
  });

  it("auto-retries screenshot polling with bounded backoff after a transient error instead of halting permanently (R3B-P1-1)", async () => {
    vi.useFakeTimers();
    try {
      const pngBytes = new Uint8Array([137, 80, 78, 71]).buffer;
      let calls = 0;
      mocks.fetchMock.mockImplementation(async () => {
        calls += 1;
        if (calls === 1) {
          return new Response("temporary error", { status: 503 });
        }
        return new Response(pngBytes, { status: 200, headers: { "content-type": "image/png" } });
      });

      const container = document.createElement("div");
      const root = createRoot(container);
      await act(async () => {
        root.render(
          <PhysicalIosDevicePreview
            httpBase="https://mac.local:4040"
            deviceId="00008130-RETRY"
            authToken={null}
            credentials={false}
            background="#000"
            onInputConnected={vi.fn(async () => {})}
          />,
        );
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(container.querySelector('[data-testid="physical-ios-device-error"]')).not.toBeNull();
      expect(calls).toBe(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_050);
      });

      expect(calls).toBeGreaterThanOrEqual(2);
      expect(container.querySelector('[data-testid="physical-ios-device-image"]')).not.toBeNull();

      act(() => root.unmount());
    } finally {
      vi.useRealTimers();
    }
  });

  it("aborts hung screenshot requests after the 10s per-request timeout (R3B-P1-1)", async () => {
    vi.useFakeTimers();
    try {
      mocks.fetchMock.mockImplementation(
        (_url: string, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => {
              const err = new Error("Aborted");
              err.name = "AbortError";
              reject(err);
            });
          }),
      );

      const container = document.createElement("div");
      const root = createRoot(container);
      await act(async () => {
        root.render(
          <PhysicalIosDevicePreview
            httpBase="https://mac.local:4040"
            deviceId="00008130-TIMEOUT"
            authToken={null}
            credentials={false}
            background="#000"
            onInputConnected={vi.fn(async () => {})}
          />,
        );
        await Promise.resolve();
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_050);
      });

      expect(container.querySelector('[data-testid="physical-ios-device-error"]')?.textContent).toContain(
        "timed out",
      );
      act(() => root.unmount());
    } finally {
      vi.useRealTimers();
    }
  });

  it("encodes multi-megabyte screenshots cleanly without Buffer (Hermes fallback parity)", () => {
    const savedBuffer = globalThis.Buffer;
    try {
      const sampleSizes = [0, 1, 2, 3, 17, 16_383, 16_384, 65_537];
      const expected = sampleSizes.map((size) => {
        const bytes = new Uint8Array(size);
        for (let i = 0; i < size; i += 1) bytes[i] = (i * 131 + 17) & 0xff;
        return { bytes, b64: savedBuffer.from(bytes).toString("base64") };
      });
      // Force the Hermes path where globalThis.Buffer is undefined.
      (globalThis as { Buffer?: typeof Buffer }).Buffer = undefined;
      for (const item of expected) {
        expect(encodeBytesToBase64(item.bytes)).toBe(item.b64);
      }
    } finally {
      globalThis.Buffer = savedBuffer;
    }
  });

  it("refreshes expired wsTicket via onUnauthorized on 401 and surfaces a stalled recovery banner over retained frames", async () => {
    vi.useFakeTimers();
    try {
      const pngBytes = new Uint8Array([137, 80, 78, 71]).buffer;
      let calls = 0;
      mocks.fetchMock.mockImplementation(async () => {
        calls += 1;
        if (calls === 1) {
          return new Response(pngBytes, { status: 200, headers: { "content-type": "image/png" } });
        }
        return new Response("unauthorized", { status: 401 });
      });

      const onUnauthorized = vi.fn(async () => {});
      const container = document.createElement("div");
      const root = createRoot(container);
      await act(async () => {
        root.render(
          <PhysicalIosDevicePreview
            httpBase="https://mac.local:4040"
            deviceId="00008130-EXP"
            authToken={null}
            query={{ wsTicket: "old-ticket" }}
            credentials={false}
            background="#000"
            onUnauthorized={onUnauthorized}
            onInputConnected={vi.fn(async () => {})}
          />,
        );
        await Promise.resolve();
        await Promise.resolve();
      });

      // First frame renders cleanly.
      expect(container.querySelector('[data-testid="physical-ios-device-image"]')).not.toBeNull();
      expect(container.querySelector('[data-testid="physical-ios-device-stalled"]')).toBeNull();

      // Next poll hits 401 (expired ticket): calls onUnauthorized once and displays the stalled recovery banner.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(650);
      });
      expect(onUnauthorized).toHaveBeenCalledTimes(1);
      expect(container.querySelector('[data-testid="physical-ios-device-stalled"]')?.textContent).toContain("401");

      // Another failed poll in the same streak does not spam onUnauthorized.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_050);
      });
      expect(onUnauthorized).toHaveBeenCalledTimes(1);

      act(() => root.unmount());
    } finally {
      vi.useRealTimers();
    }
  });
});
