// @vitest-environment jsdom
import * as Option from "effect/Option";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  goBack: vi.fn(),
  isGoat2: true,
  owners: null as Record<string, unknown> | null,
  liveView: {
    frame: null as Record<string, unknown> | null,
    unavailableReason: null as string | null,
    control: null as Record<string, unknown> | null,
    busy: false,
    errorMessage: null as string | null,
    takeControl: vi.fn(async () => {}),
    releaseControl: vi.fn(async () => {}),
    sendInput: vi.fn(async () => {}),
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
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
    disabled?: boolean;
    onPress?: (event: unknown) => void;
    onLayout?: (event: unknown) => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={() => props.onPress?.({ nativeEvent: { locationX: 50, locationY: 25 } })}
    >
      {props.children}
    </button>
  ),
  TextInput: (props: {
    testID?: string;
    value?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      data-testid={props.testID}
      value={props.value ?? ""}
      onChange={(e) => props.onChangeText?.(e.target.value)}
    />
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ goBack: mocks.goBack }),
}));
vi.mock("@react-navigation/native-stack", () => ({
  createNativeStackNavigator: () => ({
    Navigator: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Screen: ({ children }: { children?: () => ReactNode }) => (
      <div>{typeof children === "function" ? children() : null}</div>
    ),
  }),
}));
vi.mock("../../components/ui/SheetHeader", () => ({
  SheetHeader: (props: { title: string }) => <div data-testid="sheet-header">{props.title}</div>,
}));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: { title: string }) => <div data-testid="app-bar">{props.title}</div>,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: (props: {
    accessibilityLabel: string;
    disabled?: boolean;
    onPress: () => void;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.accessibilityLabel}
    </button>
  ),
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../lib/appState", () => ({ useAppForeground: () => true }));
vi.mock("../../state/entities", () => ({ useEnvironmentServerConfig: () => null }));
vi.mock("../../state/preview", () => ({
  useThreadServerBrowserTabs: () => ({ tabs: [], loaded: true }),
}));
vi.mock("../../state/session", () => ({
  usePreparedConnection: () => Option.none(),
  useEnvironmentIsGoat2Pen: () => mocks.isGoat2,
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({
  useGoat2BrowserOwners: () => mocks.owners,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: { "--color-sheet-solid": "#fff", "--color-icon": "#111" },
  }),
}));
vi.mock("./BrowserTabMenu", () => ({ BrowserTabMenu: () => null }));
vi.mock("./PreviewStreamWebView", () => ({ PreviewStreamWebView: () => null }));
vi.mock("./useGoat2LiveView", () => ({
  mapLiveViewTouchToPoint: (
    x: number,
    y: number,
    lw: number,
    lh: number,
    vw: number,
    vh: number,
  ) => (lw > 0 && lh > 0 ? { x: Math.round((x / lw) * vw), y: Math.round((y / lh) * vh) } : null),
  useGoat2LiveView: () => mocks.liveView,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));

import { BrowserPreviewRouteScreen } from "./BrowserPreviewRouteScreen";
import { liveViewCursorPosition, mapLiveViewTouchToPoint } from "./liveViewCoords";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("BrowserPreviewRouteScreen GOAT 2 live view (X-P0-2)", () => {
  beforeEach(() => {
    mocks.isGoat2 = true;
    mocks.owners = {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-1": {
          type: "browser_tab_owner",
          threadId: "t-1",
          tabId: "tab-1",
          owner: "agent",
          sequence: 1,
          generation: 1,
          title: "Private Page Title",
          url: "https://secret.example.test/account",
        },
      },
      cursors: {},
    };
    mocks.liveView = {
      frame: {
        type: "frame",
        seq: 1,
        width: 800,
        height: 600,
        viewportWidth: 1600,
        viewportHeight: 1200,
        mime: "image/jpeg",
        data: "AAECAw==",
      },
      unavailableReason: null,
      control: null,
      busy: false,
      errorMessage: null,
      takeControl: vi.fn(async () => {}),
      releaseControl: vi.fn(async () => {}),
      sendInput: vi.fn(async () => {}),
    };
  });

  it("maps touch offsets to clamped viewport coordinates including contain letterboxing (R3B-P2-1)", () => {
    expect(mapLiveViewTouchToPoint(100, 50, 200, 100, 1280, 800)).toEqual({ x: 640, y: 400 });
    expect(mapLiveViewTouchToPoint(-10, 500, 200, 100, 1280, 800)).toEqual({ x: 0, y: 800 });
    expect(mapLiveViewTouchToPoint(10, 10, 0, 100, 1280, 800)).toBeNull();
    // Portrait frame (600x1200) pillarboxed inside a 400x400 height-clamped container -> rendered rect x=[100..300], width=200.
    expect(mapLiveViewTouchToPoint(100, 200, 400, 400, 600, 1200, 600, 1200)).toEqual({
      x: 0,
      y: 600,
    });
    expect(mapLiveViewTouchToPoint(250, 100, 400, 400, 600, 1200, 600, 1200)).toEqual({
      x: 450,
      y: 300,
    });
    // Agent cursor overlay uses the same contain rect so letterboxing never shifts the cursor (R4B-P2-1).
    expect(liveViewCursorPosition(0, 0.5, 400, 400, 600, 1200)).toEqual({ left: 100, top: 200 });
    expect(liveViewCursorPosition(0.75, 0.25, 400, 400, 600, 1200)).toEqual({
      left: 250,
      top: 100,
    });
    expect(liveViewCursorPosition(0.5, 0.25, 0, 0, 600, 1200)).toEqual({
      left: "50%",
      top: "25%",
    });
  });

  it("streams GOAT 2 live frames without leaking page URL/title and wires Take/Release control + browser navigation", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    const route = {
      key: "r1",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;

    act(() => {
      root.render(<BrowserPreviewRouteScreen route={route} />);
    });

    const img = container.querySelector('[data-testid="goat2-live-view-image"]') as HTMLImageElement | null;
    expect(img?.getAttribute("src")).toBe("data:image/jpeg;base64,AAECAw==");
    // Rule 6: never render page title or URL on phone live view.
    expect(container.textContent).not.toContain("Private Page Title");
    expect(container.textContent).not.toContain("secret.example.test");

    const takeBtn = container.querySelector(
      '[data-testid="goat2-live-view-take-control"]',
    ) as HTMLButtonElement | null;
    expect(takeBtn).not.toBeNull();
    await act(async () => {
      takeBtn?.click();
    });
    expect(mocks.liveView.takeControl).toHaveBeenCalledTimes(1);

    // Once host grants control ("you"), Back/Forward/Reload & Release control become interactive.
    mocks.liveView = {
      ...mocks.liveView,
      control: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "you",
        canOperate: true,
        generation: 1,
      },
    };
    act(() => {
      root.render(<BrowserPreviewRouteScreen route={route} />);
    });

    const backBtn = container.querySelector('button[aria-label="Back"]') as HTMLButtonElement | null;
    const reloadBtn = container.querySelector(
      'button[aria-label="Reload page"]',
    ) as HTMLButtonElement | null;
    const releaseBtn = container.querySelector(
      '[data-testid="goat2-live-view-release-control"]',
    ) as HTMLButtonElement | null;
    expect(backBtn?.disabled).toBe(false);
    expect(reloadBtn?.disabled).toBe(false);

    await act(async () => {
      backBtn?.click();
      reloadBtn?.click();
      releaseBtn?.click();
    });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "history", direction: "back" });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "reload" });
    expect(mocks.liveView.releaseControl).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
  });

  it("renders a quiet masked notice when live view reports unavailable", () => {
    mocks.liveView = {
      ...mocks.liveView,
      frame: null,
      unavailableReason: "person_in_control",
    };
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(
        <BrowserPreviewRouteScreen
          route={
            {
              key: "r2",
              name: "ThreadBrowserPreview",
              params: { environmentId: "env-goat2", threadId: "t-1", surface: "desktop" as const },
            } as never
          }
        />,
      );
    });
    expect(container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
      "A person is in control",
    );
    act(() => root.unmount());
  });
});
