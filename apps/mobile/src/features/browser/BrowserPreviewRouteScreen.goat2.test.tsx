// @vitest-environment jsdom
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AuthOrchestrationOperateScope, AuthOrchestrationReadScope } from "@goat2/contracts";

const commandTokens = vi.hoisted(() => ({
  interruptTurn: { label: "interrupt turn" },
  stopComputerUse: { label: "stop computer use" },
}));

const mocks = vi.hoisted(() => ({
  goBack: vi.fn(),
  isGoat2: true,
  canRead: true,
  readDenied: false,
  canOperate: true,
  operateDenied: false,
  phoneCaps: {
    loaded: true,
    capabilities: [
      "preview_frames",
      "browser_preview_frames",
      "live_view_control",
      "desktop_live_view_control",
      "computer_use_stop",
    ] as ReadonlyArray<string>,
  },
  hostComputerUseState: null as { readonly emergencyStopped: boolean; readonly reason?: string | null } | null,
  threadShell: null as { readonly source: { readonly remoteMachine?: { readonly nodeId: string; readonly name: string } } } | null,
  threadShellRefs: [] as unknown[],
  owners: null as Record<string, unknown> | null,
  lastLiveViewParams: null as Record<string, unknown> | null,
  remoteLiveAccess: { status: "loading" } as Record<string, unknown>,
  remoteLiveAccessEnabled: [] as boolean[],
  interruptTurn: vi.fn(async () => AsyncResult.success(undefined) as AsyncResult.AsyncResult<unknown, unknown>),
  stopComputerUse: vi.fn(async () => AsyncResult.success({ stopped: true }) as AsyncResult.AsyncResult<unknown, unknown>),
  liveView: {
    frame: null as Record<string, unknown> | null,
    unavailableReason: null as string | null,
    control: null as Record<string, unknown> | null,
    busy: false,
    errorMessage: null as string | null,
    takeControl: vi.fn(async () => ({ ok: true }) as { readonly ok: boolean; readonly errorMessage?: string }),
    releaseControl: vi.fn(async () => ({ ok: true }) as { readonly ok: boolean; readonly errorMessage?: string }),
    cancelAndReleaseControl: vi.fn(async () => ({ ok: true }) as { readonly ok: boolean; readonly errorMessage?: string }),
    sendInput: vi.fn(async () => {}),
    navigate: vi.fn(async (_url: string) => ({ ok: true }) as { readonly ok: boolean; readonly openedTabId?: string }),
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  KeyboardAvoidingView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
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
    placeholder?: string;
    accessibilityLabel?: string;
    editable?: boolean;
    onChangeText?: (value: string) => void;
    onSubmitEditing?: () => void;
  }) => (
    <input
      data-testid={props.testID}
      value={props.value ?? ""}
      placeholder={props.placeholder}
      aria-label={props.accessibilityLabel}
      disabled={props.editable === false}
      onChange={(e) => props.onChangeText?.(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") props.onSubmitEditing?.();
      }}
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
  AppBar: (props: { title: string; menus?: ReadonlyArray<{ readonly items: ReadonlyArray<{ readonly id: string; readonly title: string }> }> }) => (
    <div data-testid="app-bar" data-tabs={JSON.stringify(props.menus?.[0]?.items.map((i) => ({ id: i.id, title: i.title })) ?? [])}>
      {props.title}
    </div>
  ),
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
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => null,
  useThreadShell: (ref: unknown) => {
    mocks.threadShellRefs.push(ref);
    return ref === null ? null : mocks.threadShell;
  },
}));
vi.mock("../../state/preview", () => ({
  useThreadServerBrowserTabs: () => ({ tabs: [], loaded: true }),
}));
vi.mock("../../state/session", () => ({
  usePreparedConnection: () => Option.none(),
  useEnvironmentIsGoat2Pen: () => mocks.isGoat2,
  useEnvironmentScope: (_envId: unknown, scope: string) =>
    scope === AuthOrchestrationReadScope
      ? mocks.canRead
      : scope === AuthOrchestrationOperateScope
        ? mocks.canOperate
        : false,
  useEnvironmentScopeDenied: (_envId: unknown, scope: string) =>
    scope === AuthOrchestrationReadScope
      ? mocks.readDenied
      : scope === AuthOrchestrationOperateScope
        ? mocks.operateDenied
        : false,
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP: "computer_use_stop",
  hasGoat2PhoneCapability: (caps: ReadonlyArray<string>, cap: string) => caps.includes(cap),
  useGoat2BrowserOwners: () => mocks.owners,
  useGoat2PhoneCapabilities: () => mocks.phoneCaps,
  useHostComputerUseState: () => mocks.hostComputerUseState,
}));
vi.mock("../../state/threads", () => ({
  threadEnvironment: {
    interruptTurn: commandTokens.interruptTurn,
  },
}));
vi.mock("../threads/MobileComputerUseEmergencyStop", () => ({
  stopHostComputerUseCommand: commandTokens.stopComputerUse,
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: unknown) => {
    if (cmd === commandTokens.interruptTurn) return mocks.interruptTurn;
    if (cmd === commandTokens.stopComputerUse) return mocks.stopComputerUse;
    return vi.fn();
  },
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: { "--color-sheet-solid": "#fff", "--color-icon": "#111" },
  }),
}));
vi.mock("./BrowserTabMenu", () => ({ BrowserTabMenu: () => null }));
vi.mock("../settings/remoteLiveAccess/useRemoteLiveAccess", () => ({
  useRemoteLiveAccess: (_environmentId: unknown, enabled: boolean) => {
    mocks.remoteLiveAccessEnabled.push(enabled);
    return mocks.remoteLiveAccess;
  },
}));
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
  useGoat2LiveView: (params: Record<string, unknown>) => {
    mocks.lastLiveViewParams = params;
    return mocks.liveView;
  },
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, string>) => {
    if (!vars) return source;
    return Object.entries(vars).reduce(
      (acc, [key, value]) => acc.replace(`{${key}}`, value),
      source,
    );
  },
}));

import { BrowserPreviewRouteScreen } from "./BrowserPreviewRouteScreen";
import { liveViewCursorPosition, mapLiveViewTouchToPoint } from "./liveViewCoords";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function typeInto(input: HTMLInputElement, value: string) {
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setValue?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

const controlling = {
  threadId: "t-1",
  surface: "browser",
  tabId: "tab-1",
  controller: "you",
  canOperate: true,
  generation: 1,
};

function renderLiveView(surface: "browser" | "desktop" = "browser") {
  const container = document.createElement("div");
  const root = createRoot(container);
  const route = {
    key: `r-address-${surface}`,
    name: "ThreadBrowserPreview",
    params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface },
  } as never;
  act(() => {
    root.render(<BrowserPreviewRouteScreen route={route} />);
  });
  const address = () =>
    container.querySelector('[data-testid="goat2-live-view-address"]') as HTMLInputElement | null;
  const go = () =>
    container.querySelector('[data-testid="goat2-live-view-address-go"]') as HTMLButtonElement | null;
  const error = () => container.querySelector('[data-testid="goat2-live-view-address-error"]');
  return { container, root, address, go, error };
}

describe("BrowserPreviewRouteScreen GOAT 2 live view (X-P0-2 / P3-18)", () => {
  beforeEach(() => {
    mocks.isGoat2 = true;
    mocks.canRead = true;
    mocks.readDenied = false;
    mocks.canOperate = true;
    mocks.operateDenied = false;
    mocks.phoneCaps = {
      loaded: true,
      capabilities: [
        "preview_frames",
        "browser_preview_frames",
        "live_view_control",
        "desktop_live_view_control",
        "computer_use_stop",
      ],
    };
    mocks.hostComputerUseState = null;
    mocks.threadShell = null;
    mocks.threadShellRefs = [];
    mocks.lastLiveViewParams = null;
    mocks.remoteLiveAccess = { status: "loading" };
    mocks.remoteLiveAccessEnabled = [];
    mocks.interruptTurn.mockReset().mockResolvedValue(AsyncResult.success(undefined));
    mocks.stopComputerUse.mockReset().mockResolvedValue(AsyncResult.success({ stopped: true }));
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
      takeControl: vi.fn(async () => ({ ok: true })),
      releaseControl: vi.fn(async () => ({ ok: true })),
      cancelAndReleaseControl: vi.fn(async () => ({ ok: true })),
      sendInput: vi.fn(async () => {}),
      navigate: vi.fn(async (_url: string) => ({ ok: true }) as { readonly ok: boolean; readonly openedTabId?: string }),
    };
  });

  it("opens a typed address in the live browser through navigate, adding https:// to a bare host", async () => {
    mocks.liveView = { ...mocks.liveView, control: controlling };
    const view = renderLiveView();
    const address = view.address();
    expect(address).not.toBeNull();
    expect(address?.disabled).toBe(false);
    expect(address?.value).toBe("");
    expect(address?.placeholder).toBe("Enter a URL");
    expect(view.go()?.disabled).toBe(true);

    act(() => typeInto(address!, "  example.com/docs?q=1 "));
    expect(view.go()?.disabled).toBe(false);
    await act(async () => {
      view.go()?.click();
    });
    expect(mocks.liveView.navigate).toHaveBeenCalledTimes(1);
    expect(mocks.liveView.navigate).toHaveBeenCalledWith("https://example.com/docs?q=1");
    expect(view.address()?.value).toBe("https://example.com/docs?q=1");
    expect(view.error()).toBeNull();

    // The keyboard's Go key submits too, and an explicit http:// is kept.
    act(() => typeInto(view.address()!, "http://192.168.1.20:8080"));
    await act(async () => {
      view.address()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(mocks.liveView.navigate).toHaveBeenLastCalledWith("http://192.168.1.20:8080/");
    act(() => view.root.unmount());
  });

  it("refuses javascript:, file: and other non-web addresses before anything reaches the host", async () => {
    mocks.liveView = { ...mocks.liveView, control: controlling };
    const view = renderLiveView();
    for (const unsafe of [
      "javascript:alert(document.cookie)",
      "JavaScript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "about:blank",
      "chrome://settings",
    ]) {
      act(() => typeInto(view.address()!, unsafe));
      await act(async () => {
        view.go()?.click();
      });
      expect(view.error()?.textContent).toBe("Enter an http or https URL.");
      expect(view.address()?.value).toBe(unsafe);
    }
    expect(mocks.liveView.navigate).not.toHaveBeenCalled();

    // Editing clears the refusal; a safe address then goes through.
    act(() => typeInto(view.address()!, "goat.example"));
    expect(view.error()).toBeNull();
    await act(async () => {
      view.go()?.click();
    });
    expect(mocks.liveView.navigate).toHaveBeenCalledWith("https://goat.example/");
    act(() => view.root.unmount());
  });

  it("follows the new tab when the host opened the address there because the shown tab was gone", async () => {
    mocks.owners = {
      ...mocks.owners,
      tabs: {
        ...(mocks.owners?.tabs as Record<string, unknown>),
        "tab-2": { type: "browser_tab_owner", threadId: "t-1", tabId: "tab-2", owner: "person", sequence: 2, generation: 1 },
      },
    };
    mocks.liveView = {
      ...mocks.liveView,
      control: controlling,
      navigate: vi.fn(async (_url: string) => ({ ok: true, openedTabId: "tab-2" })),
    };
    const view = renderLiveView();
    expect(mocks.lastLiveViewParams?.tabId).toBe("tab-1");
    act(() => typeInto(view.address()!, "example.com"));
    await act(async () => {
      view.go()?.click();
    });
    expect(mocks.liveView.navigate).toHaveBeenCalledWith("https://example.com/");
    expect(mocks.lastLiveViewParams?.tabId).toBe("tab-2");
    act(() => view.root.unmount());
  });

  it("offers the address bar only to a phone that may steer this browser", () => {
    // Desktop live view has no address.
    let view = renderLiveView("desktop");
    expect(view.address()).toBeNull();
    act(() => view.root.unmount());

    // No operate scope: view only, no bar.
    mocks.canOperate = false;
    view = renderLiveView();
    expect(view.address()).toBeNull();
    act(() => view.root.unmount());
    mocks.canOperate = true;

    // Host without live control: no bar.
    mocks.phoneCaps = { loaded: true, capabilities: ["preview_frames", "browser_preview_frames"] };
    view = renderLiveView();
    expect(view.address()).toBeNull();
    act(() => view.root.unmount());
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["preview_frames", "browser_preview_frames", "live_view_control"],
    };

    // Watching: shown, locked until this phone takes control (the host opens addresses only for the lease holder).
    view = renderLiveView();
    expect(view.address()?.disabled).toBe(true);
    act(() => view.root.unmount());
    mocks.liveView = { ...mocks.liveView, control: controlling };
    view = renderLiveView();
    expect(view.address()?.disabled).toBe(false);
    act(() => view.root.unmount());

    // Another viewer holds the tab: shown, but locked.
    mocks.liveView = {
      ...mocks.liveView,
      control: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "anotherViewer",
        canOperate: false,
        generation: 2,
      },
    };
    view = renderLiveView();
    expect(view.address()?.disabled).toBe(true);
    act(() => typeInto(view.address()!, "example.com"));
    expect(view.go()?.disabled).toBe(true);
    act(() => view.root.unmount());
    expect(mocks.liveView.navigate).not.toHaveBeenCalled();
  });

  it("maps touch offsets to clamped viewport coordinates including contain letterboxing (R3B-P2-1)", () => {
    expect(mapLiveViewTouchToPoint(100, 50, 200, 100, 1280, 800)).toEqual({ x: 640, y: 400 });
    expect(mapLiveViewTouchToPoint(-10, 500, 200, 100, 1280, 800)).toEqual({ x: 0, y: 800 });
    expect(mapLiveViewTouchToPoint(10, 10, 0, 100, 1280, 800)).toBeNull();
    expect(mapLiveViewTouchToPoint(100, 200, 400, 400, 600, 1200, 600, 1200)).toEqual({
      x: 0,
      y: 600,
    });
    expect(mapLiveViewTouchToPoint(250, 100, 400, 400, 600, 1200, 600, 1200)).toEqual({
      x: 450,
      y: 300,
    });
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

  it("streams GOAT 2 live frames without leaking page URL/title, shows You are controlling banner, and wires Take/Release + nav", async () => {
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
    expect(container.textContent).not.toContain("Private Page Title");
    expect(container.textContent).not.toContain("secret.example.test");
    expect(container.querySelector('[data-testid="goat2-live-view-controlling-banner"]')).toBeNull();

    const takeBtn = container.querySelector(
      '[data-testid="goat2-live-view-take-control"]',
    ) as HTMLButtonElement | null;
    expect(takeBtn?.disabled).toBe(false);
    await act(async () => {
      takeBtn?.click();
    });
    expect(mocks.liveView.takeControl).toHaveBeenCalledTimes(1);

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

    expect(
      container.querySelector('[data-testid="goat2-live-view-controlling-banner"]')?.textContent,
    ).toContain("You are controlling");
    const input = container.querySelector(
      '[data-testid="goat2-live-view-text-input"]',
    ) as HTMLInputElement | null;
    expect(input?.placeholder).toBe("Type into the browser...");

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

  it("renders honest localized notices for private, paused, windowGone, host_unsupported, remote_unsupported, and permission_denied", () => {
    const cases: ReadonlyArray<readonly [string, "browser" | "desktop", string]> = [
      ["private", "browser", "Hidden for privacy while sensitive content is on screen."],
      ["paused", "browser", "A person is in control"],
      ["person_in_control", "desktop", "A person is in control"],
      ["windowGone", "browser", "This tab was closed."],
      ["windowUnknown", "browser", "Waiting for browser tab..."],
      ["screenRecordingNotGranted", "desktop", "Allow Screen Recording on the host to view live frames."],
      ["appNotApproved", "desktop", "This app is not approved for the agent."],
      ["remote_unsupported", "browser", "Update the paired host to view live frames from remote machines."],
      ["permission_denied", "browser", "This device does not have permission to view live frames."],
    ];

    for (const [reason, surface, expected] of cases) {
      mocks.liveView = { ...mocks.liveView, frame: null, unavailableReason: reason };
      const container = document.createElement("div");
      const root = createRoot(container);
      act(() => {
        root.render(
          <BrowserPreviewRouteScreen
            route={
              {
                key: `r-${reason}`,
                name: "ThreadBrowserPreview",
                params: { environmentId: "env-goat2", threadId: "t-1", surface },
              } as never
            }
          />,
        );
      });
      expect(
        container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent,
      ).toContain(expected);
      act(() => root.unmount());
    }
  });

  it("honestly gates unsupported host capabilities, denied scopes, unverified scopes, and anotherViewer", () => {
    const route = {
      key: "r-caps",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;

    // 1. Host does not advertise browser_preview_frames (e.g. GOAT2_MOBILE_LIVE_VIEW off)
    mocks.phoneCaps = { loaded: true, capabilities: ["computer_use_stop"] };
    const c1 = document.createElement("div");
    const r1 = createRoot(c1);
    act(() => r1.render(<BrowserPreviewRouteScreen route={route} />));
    expect(mocks.lastLiveViewParams?.canStream).toBe(false);
    expect(mocks.lastLiveViewParams?.canControl).toBe(false);
    expect(c1.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
      "Live browser view is not enabled on this host.",
    );
    expect(
      (c1.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement)?.disabled,
    ).toBe(true);
    act(() => r1.unmount());

    // 2. Host streams frames but lacks live_view_control -> read-only notice & disabled Take control
    mocks.phoneCaps = { loaded: true, capabilities: ["browser_preview_frames"] };
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(c2.querySelector('[data-testid="goat2-live-view-image"]')).not.toBeNull();
    expect(c2.querySelector('[data-testid="goat2-live-view-status-notice"]')?.textContent).toContain(
      "Live control is not enabled on this host.",
    );
    expect(
      (c2.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement)?.disabled,
    ).toBe(true);
    act(() => r2.unmount());

    // 3. Session lacks orchestration:operate (unverified / denied) -> fails closed
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["browser_preview_frames", "live_view_control"],
    };
    mocks.canOperate = false;
    mocks.operateDenied = true;
    const c3 = document.createElement("div");
    const r3 = createRoot(c3);
    act(() => r3.render(<BrowserPreviewRouteScreen route={route} />));
    expect(mocks.lastLiveViewParams?.canControl).toBe(false);
    expect(c3.querySelector('[data-testid="goat2-live-view-status-notice"]')?.textContent).toContain(
      "This device does not have permission to take control.",
    );
    expect(c3.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();
    act(() => r3.unmount());

    // 4. Another viewer holds control
    mocks.canOperate = true;
    mocks.operateDenied = false;
    mocks.liveView = {
      ...mocks.liveView,
      control: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "anotherViewer",
        canOperate: false,
        generation: 2,
      },
    };
    const c4 = document.createElement("div");
    const r4 = createRoot(c4);
    act(() => r4.render(<BrowserPreviewRouteScreen route={route} />));
    expect(c4.querySelector('[data-testid="goat2-live-view-status-notice"]')?.textContent).toContain(
      "Another viewer is in control.",
    );
    expect(
      (c4.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement)?.disabled,
    ).toBe(true);
    act(() => r4.unmount());
  });

  it("stops the agent's browser control through stop_computer_use and never interrupts the thread turn", async () => {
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
      cancelAndReleaseControl: vi.fn(async () => ({
        ok: false,
        errorMessage: "Release timed out",
      })),
    };
    const route = {
      key: "r-stop-browser",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));

    const stopBtn = container.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;
    expect(stopBtn).not.toBeNull();
    await act(async () => {
      stopBtn?.click();
      await Promise.resolve();
    });

    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    expect(mocks.stopComputerUse).toHaveBeenCalledTimes(1);
    expect(mocks.stopComputerUse).toHaveBeenCalledWith({
      environmentId: "env-goat2",
      input: { reason: "Browser control stop requested from mobile live view" },
    });
    expect(mocks.liveView.cancelAndReleaseControl).toHaveBeenCalledTimes(1);
    expect(
      container.querySelector('[data-testid="goat2-live-view-stopped-status"]')?.textContent,
    ).toBe("Browser control stopped. The conversation keeps going. Resume on desktop.");
    // The page stays visible: only the agent's control stopped, not the browser or the thread.
    expect(container.querySelector('[data-testid="goat2-live-view-image"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-error"]')?.textContent).toContain(
      "Release timed out",
    );

    // If the host refuses the stop, never falsely report the browser as stopped.
    mocks.stopComputerUse.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail(new Error("Host unreachable"))),
    );
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    const stopBtn2 = c2.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;
    await act(async () => {
      stopBtn2?.click();
      await Promise.resolve();
    });
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    expect(c2.querySelector('[data-testid="goat2-live-view-stopped-status"]')).toBeNull();
    expect(c2.querySelector('[data-testid="goat2-live-view-stop"]')).not.toBeNull();
    expect(c2.querySelector('[data-testid="goat2-live-view-error"]')?.textContent).toContain(
      "Host unreachable",
    );

    // A failure without a message falls back to browser wording, not thread wording.
    mocks.stopComputerUse.mockResolvedValueOnce(AsyncResult.failure(Cause.fail("refused")));
    const c3 = document.createElement("div");
    const r3 = createRoot(c3);
    act(() => r3.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      (c3.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null)?.click();
      await Promise.resolve();
    });
    expect(c3.querySelector('[data-testid="goat2-live-view-error"]')?.textContent).toBe(
      "Could not stop browser control.",
    );
    expect(c3.querySelector('[data-testid="goat2-live-view-stopped-status"]')).toBeNull();

    act(() => {
      root.unmount();
      r2.unmount();
      r3.unmount();
    });
  });

  it("stops browser control of another machine's thread on that machine and keeps the stopped state until the person takes over", async () => {
    const remoteTid = "goat2-remote:peer-studio:t-99";
    // The owners stream is relayed by the paired machine and carries ITS label, never the peer's.
    mocks.owners = {
      ready: true,
      epoch: "e",
      machine: "Home Mac",
      tabs: {
        "tab-1": {
          type: "browser_tab_owner",
          threadId: remoteTid,
          tabId: "tab-1",
          owner: "agent",
          sequence: 1,
          generation: 1,
        },
      },
      cursors: {},
    };
    mocks.threadShell = { source: { remoteMachine: { nodeId: "peer-studio", name: "Mac Studio" } } };
    const route = {
      key: "r-stop-browser-remote",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: remoteTid, tabId: "tab-1", surface: "browser" as const },
    } as never;
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));

    await act(async () => {
      (container.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null)?.click();
      await Promise.resolve();
    });

    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    expect(mocks.stopComputerUse).toHaveBeenCalledWith({
      environmentId: "env-goat2",
      input: {
        reason: "Browser control stop requested from mobile live view",
        machine: { nodeId: "peer-studio", name: "Mac Studio" },
        threadId: remoteTid,
      },
    });
    expect(
      container.querySelector('[data-testid="goat2-live-view-stopped-status"]')?.textContent,
    ).toBe("Browser control stopped. The conversation keeps going. Resume on desktop.");

    // Browser frames keep flowing after a stop, so a fresh frame is no sign of a resume.
    mocks.liveView = {
      ...mocks.liveView,
      frame: { ...(mocks.liveView.frame as Record<string, unknown>), seq: 9, capturedAt: Date.now() + 60_000 },
    };
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();

    // A takeover the host refuses leaves the stop in place: the note stays.
    const take = container.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement | null;
    expect(take?.disabled).toBe(false);
    mocks.liveView.takeControl.mockResolvedValueOnce({ ok: false, errorMessage: "Tab is busy" });
    await act(async () => {
      take?.click();
      await Promise.resolve();
    });
    expect(mocks.liveView.takeControl).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).not.toBeNull();

    // The person may still drive the page; holding it clears the local stopped note.
    await act(async () => {
      (container.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement | null)?.click();
      await Promise.resolve();
    });
    expect(mocks.liveView.takeControl).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).toBeNull();
    expect(
      container.querySelector('[data-testid="goat2-live-view-stop-notice"]')?.textContent,
    ).toBe(
      "Stop pauses all agent control of browsers, screens and devices on Mac Studio right away. The conversation keeps going. Resume on desktop.",
    );

    act(() => root.unmount());

    // Without a thread card naming the peer, Stop names the peer by its node id, still never the paired machine.
    mocks.threadShell = null;
    mocks.stopComputerUse.mockClear();
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(c2.querySelector('[data-testid="goat2-live-view-stop-notice"]')?.textContent).toContain("on peer-studio right away");
    await act(async () => {
      (c2.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null)?.click();
      await Promise.resolve();
    });
    expect(mocks.stopComputerUse).toHaveBeenCalledWith({
      environmentId: "env-goat2",
      input: {
        reason: "Browser control stop requested from mobile live view",
        machine: { nodeId: "peer-studio", name: "peer-studio" },
        threadId: remoteTid,
      },
    });
    expect(c2.textContent).not.toContain("Home Mac");
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    act(() => r2.unmount());
  });

  it("clears a local browser stop on a newer host state that is no longer stopped, never on the pre-stop state", async () => {
    const route = {
      key: "r-browser-missed-resume",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;
    const preStop = { emergencyStopped: false };
    mocks.hostComputerUseState = preStop;
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      (container.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null)?.click();
      await Promise.resolve();
    });
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).not.toBeNull();

    // The state shown when Stop acked predates the stop: it is no sign of a resume.
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();

    // The stopped broadcast was missed (backgrounded, or resumed on desktop before it arrived):
    // a newer state that is not stopped means the host resumed, so Stop comes back.
    mocks.hostComputerUseState = { emergencyStopped: false };
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).not.toBeNull();
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    act(() => root.unmount());
  });

  it("settles a local stop against the host state known when Stop was pressed, whatever lands while it is pending", async () => {
    const route = {
      key: "r-browser-pending-stop",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;
    const preStop = { emergencyStopped: false };
    const deferredAck = () => {
      let ack: (value: AsyncResult.AsyncResult<unknown, unknown>) => void = () => {};
      mocks.stopComputerUse.mockImplementationOnce(
        () => new Promise<AsyncResult.AsyncResult<unknown, unknown>>((resolve) => { ack = resolve; }),
      );
      return () => ack(AsyncResult.success({ stopped: true }));
    };
    const stoppedStatus = (c: HTMLElement) => c.querySelector('[data-testid="goat2-live-view-stopped-status"]');
    const stopButton = (c: HTMLElement) => c.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;

    // The host stops and is resumed on desktop before the stop's reply arrives: Stop comes back.
    mocks.hostComputerUseState = preStop;
    let resolveAck = deferredAck();
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      stopButton(container)?.click();
      await Promise.resolve();
    });
    mocks.hostComputerUseState = { emergencyStopped: true };
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    mocks.hostComputerUseState = { emergencyStopped: false };
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      resolveAck();
      await Promise.resolve();
    });
    expect(stoppedStatus(container)).toBeNull();
    expect(stopButton(container)).not.toBeNull();
    act(() => root.unmount());

    // Backgrounded while pending: the paused stream drops to null, then replays the cached pre-stop
    // state on return. That replay is no resume, so the stop holds until the host really resumes.
    mocks.hostComputerUseState = preStop;
    resolveAck = deferredAck();
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      stopButton(c2)?.click();
      await Promise.resolve();
    });
    mocks.hostComputerUseState = null;
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    await act(async () => {
      resolveAck();
      await Promise.resolve();
    });
    mocks.hostComputerUseState = preStop;
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(stoppedStatus(c2)).not.toBeNull();
    expect(stopButton(c2)).toBeNull();
    mocks.hostComputerUseState = { emergencyStopped: true };
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(stoppedStatus(c2)).not.toBeNull();
    mocks.hostComputerUseState = { emergencyStopped: false };
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(stoppedStatus(c2)).toBeNull();
    expect(stopButton(c2)).not.toBeNull();
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    act(() => r2.unmount());
  });

  it("follows this host's emergency stop state for a local browser and hides Stop on a host without computer_use_stop", () => {
    const route = {
      key: "r-browser-host-state",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-1", surface: "browser" as const },
    } as never;
    mocks.hostComputerUseState = { emergencyStopped: true, reason: "Stopped on desktop" };
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    expect(
      container.querySelector('[data-testid="goat2-live-view-stopped-status"]')?.textContent,
    ).toBe("Browser control stopped. The conversation keeps going. Resume on desktop.");
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();
    expect(container.querySelector('[data-testid="goat2-live-view-image"]')).not.toBeNull();

    mocks.hostComputerUseState = { emergencyStopped: false };
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));
    expect(container.querySelector('[data-testid="goat2-live-view-stopped-status"]')).toBeNull();
    const resumedStop = container.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;
    expect(resumedStop?.getAttribute("aria-label")).toBe("Stop browser control");
    expect(resumedStop?.textContent).toContain("Stop browser control");
    expect(
      container.querySelector('[data-testid="goat2-live-view-stop-notice"]')?.textContent,
    ).toBe(
      "Stop pauses all agent control of browsers, screens and devices on this machine right away. The conversation keeps going. Resume on desktop.",
    );
    act(() => root.unmount());

    // An older host without computer_use_stop gets no Stop at all: never a thread interrupt in its place.
    mocks.hostComputerUseState = null;
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["preview_frames", "browser_preview_frames", "live_view_control"],
    };
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    act(() => r2.render(<BrowserPreviewRouteScreen route={route} />));
    expect(c2.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();
    expect(c2.querySelector('[data-testid="goat2-live-view-stop-notice"]')).toBeNull();
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    act(() => r2.unmount());
  });

  it("keeps desktop machine-wide stop disclosure visible alongside anotherViewer, forwards remote target, and recovers when desktop resumes", async () => {
    const remoteTid = "goat2-remote:peer-studio:t-99";
    mocks.owners = { ready: true, epoch: "e", machine: "Home Mac", tabs: {}, cursors: {} };
    mocks.threadShell = { source: { remoteMachine: { nodeId: "peer-studio", name: "Mac Studio" } } };
    mocks.liveView = {
      ...mocks.liveView,
      control: {
        threadId: remoteTid,
        surface: "desktop",
        controller: "anotherViewer",
        canOperate: false,
        generation: 1,
      },
    };
    const route = {
      key: "r-stop-desktop",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: remoteTid, surface: "desktop" as const },
    } as never;

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));

    // Both status notice (anotherViewer) and persistent machine-wide stop disclosure render together.
    expect(
      container.querySelector('[data-testid="goat2-live-view-status-notice"]')?.textContent,
    ).toContain("Another viewer is in control.");
    expect(
      container.querySelector('[data-testid="goat2-live-view-stop-notice"]')?.textContent,
    ).toBe(
      "Stop pauses all agent control of browsers, screens and devices on Mac Studio right away. The conversation keeps going. Resume on desktop.",
    );

    const stopBtn = container.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;
    expect(stopBtn?.getAttribute("aria-label")).toBe("Stop screen control");
    expect(stopBtn?.textContent).toContain("Stop screen control");
    await act(async () => {
      stopBtn?.click();
      await Promise.resolve();
    });

    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    expect(mocks.stopComputerUse).toHaveBeenCalledWith({
      environmentId: "env-goat2",
      input: {
        reason: "Emergency stop requested from mobile live view",
        machine: { nodeId: "peer-studio", name: "Mac Studio" },
        threadId: remoteTid,
      },
    });
    expect(
      container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent,
    ).toContain("Computer use stopped");
    expect(
      container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent,
    ).toContain("Resume on desktop");
    expect(container.querySelector('[data-testid="goat2-live-view-stop"]')).toBeNull();
    expect(container.textContent).not.toContain("Resume computer use");

    // Local desktop recovers cleanly when authoritative host state broadcasts stopped -> resumed,
    // and NEVER clears prematurely when an in-flight pre-stop frame arrives after Stop acks.
    const localRoute = {
      key: "r-stop-desktop-local",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-local", surface: "desktop" as const },
    } as never;
    mocks.liveView = { ...mocks.liveView, control: null };
    mocks.hostComputerUseState = { emergencyStopped: false };
    const cLocal = document.createElement("div");
    const rLocal = createRoot(cLocal);
    act(() => rLocal.render(<BrowserPreviewRouteScreen route={localRoute} />));
    const localStopBtn = cLocal.querySelector('[data-testid="goat2-live-view-stop"]') as HTMLButtonElement | null;
    await act(async () => {
      localStopBtn?.click();
      await Promise.resolve();
    });
    expect(mocks.stopComputerUse).toHaveBeenLastCalledWith({
      environmentId: "env-goat2",
      input: { reason: "Emergency stop requested from mobile live view" },
    });
    expect(mocks.interruptTurn).not.toHaveBeenCalled();
    expect(cLocal.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
      "Computer use stopped",
    );

    // An in-flight pre-stop frame with higher seq must NOT clear the local desktop stopped state.
    mocks.liveView = {
      ...mocks.liveView,
      frame: {
        ...(mocks.liveView.frame as Record<string, unknown>),
        seq: 2,
        capturedAt: Date.now() - 5_000,
      },
    };
    act(() => rLocal.render(<BrowserPreviewRouteScreen route={localRoute} />));
    expect(cLocal.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
      "Computer use stopped",
    );
    expect(
      (cLocal.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement)?.disabled,
    ).toBe(true);

    mocks.hostComputerUseState = { emergencyStopped: true };
    act(() => rLocal.render(<BrowserPreviewRouteScreen route={localRoute} />));
    mocks.hostComputerUseState = { emergencyStopped: false };
    act(() => rLocal.render(<BrowserPreviewRouteScreen route={localRoute} />));

    // After desktop resumes, the live frame renders again instead of staying stuck on Stopped.
    expect(cLocal.querySelector('[data-testid="goat2-live-view-image"]')).not.toBeNull();
    expect(cLocal.querySelector('[data-testid="goat2-live-view-unavailable"]')).toBeNull();

    act(() => {
      root.unmount();
      rLocal.unmount();
    });
  });

  it("falls back deterministically when initial tabId closes while keeping person-owned tabs selectable without leaking title/URL", () => {
    mocks.owners = {
      ready: true,
      epoch: "ep-1",
      machine: "Mac",
      tabs: {
        "tab-person": {
          type: "browser_tab_owner",
          threadId: "t-1",
          tabId: "tab-person",
          owner: "person",
          sequence: 2,
          generation: 1,
          title: "Top Secret Portal",
          url: "https://topsecret.example.test/",
        },
        "tab-person-2": {
          type: "browser_tab_owner",
          threadId: "t-1",
          tabId: "tab-person-2",
          owner: "person",
          sequence: 3,
          generation: 1,
          title: "Another Secret",
          url: "https://another.example.test/",
        },
      },
      cursors: {},
    };
    const route = {
      key: "r-closed-tab",
      name: "ThreadBrowserPreview",
      params: { environmentId: "env-goat2", threadId: "t-1", tabId: "tab-gone", surface: "browser" as const },
    } as never;

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<BrowserPreviewRouteScreen route={route} />));

    expect(mocks.lastLiveViewParams?.tabId).toBe("tab-person");
    expect(container.textContent).not.toContain("Top Secret Portal");
    expect(container.textContent).not.toContain("topsecret.example.test");
    const tabsAttr = container.querySelector('[data-testid="app-bar"]')?.getAttribute("data-tabs");
    expect(tabsAttr).toContain("tab-person");
    expect(tabsAttr).toContain("tab-person-2");

    act(() => root.unmount());
  });

  describe("remote live access (owner 2026-12-09)", () => {
    const access = (desktop: string, browser: string) => ({
      status: "supported",
      access: { devices: "control", desktop, browser },
    });
    const render = (params: Record<string, string>) => {
      const container = document.createElement("div");
      const root = createRoot(container);
      act(() => {
        root.render(
          <BrowserPreviewRouteScreen
            route={{ key: "r1", name: "ThreadBrowserPreview", params: { environmentId: "env-goat2", ...params } } as never}
          />,
        );
      });
      return { container, unmount: () => act(() => root.unmount()) };
    };
    const takeControl = (container: HTMLElement) =>
      container.querySelector('[data-testid="goat2-live-view-take-control"]') as HTMLButtonElement | null;

    it("view only on the paired host hides Take control, keeps the frames and says so", () => {
      mocks.remoteLiveAccess = access("control", "view");
      const view = render({ threadId: "t-1", tabId: "tab-1", surface: "browser" });
      expect(takeControl(view.container)).toBeNull();
      expect(view.container.querySelector('[data-testid="goat2-live-view-image"]')).not.toBeNull();
      expect(view.container.querySelector('[data-testid="goat2-live-view-status-notice"]')?.textContent).toBe(
        "View only. This machine lets other devices watch its browser tabs but not control them.",
      );
      expect(mocks.lastLiveViewParams).toMatchObject({ canStream: true, canControl: false });
      view.unmount();
    });

    it("off on the paired host never opens the stream and names the surface", () => {
      mocks.remoteLiveAccess = access("off", "control");
      const view = render({ threadId: "t-1", surface: "desktop" });
      expect(mocks.lastLiveViewParams).toMatchObject({ canStream: false });
      expect(view.container.querySelector('[data-testid="goat2-live-view-image"]')).toBeNull();
      expect(view.container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
        "This machine does not share its desktop with other devices.",
      );
      expect(takeControl(view.container)?.disabled).toBe(true);
      view.unmount();
    });

    it("control (the default) and a host that does not enforce it leave Take control alone", () => {
      for (const state of [access("control", "control"), { status: "outdated" }, { status: "loading" }]) {
        mocks.remoteLiveAccess = state;
        const view = render({ threadId: "t-1", tabId: "tab-1", surface: "browser" });
        expect(takeControl(view.container)?.disabled).toBe(false);
        expect(view.container.querySelector('[data-testid="goat2-live-view-status-notice"]')).toBeNull();
        view.unmount();
      }
    });

    it("another machine's thread ignores the paired host's setting and shows that machine's refusal", () => {
      mocks.remoteLiveAccess = access("off", "off");
      mocks.liveView = { ...mocks.liveView, frame: null, unavailableReason: "live_access_revoked" };
      const view = render({ threadId: "goat2-remote:peer-studio:t-99", tabId: "tab-1", surface: "browser" });
      expect(mocks.remoteLiveAccessEnabled.every((enabled) => !enabled)).toBe(true);
      expect(mocks.lastLiveViewParams).toMatchObject({ canStream: true });
      expect(view.container.querySelector('[data-testid="goat2-live-view-unavailable"]')?.textContent).toContain(
        "Live access on this machine changed. Open the live view again.",
      );
      expect(takeControl(view.container)?.disabled).toBe(true);
      view.unmount();
    });
  });
});
