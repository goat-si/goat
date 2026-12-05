// @vitest-environment jsdom
import { act, createElement, forwardRef, useImperativeHandle, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { Goat2LiveViewOverlayReason } from "./useGoat2LiveViewBridge";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  focused: true,
  foreground: true,
  phoneCaps: {
    loaded: true,
    capabilities: ["browser_preview_frames", "live_view_control"] as ReadonlyArray<string>,
  },
  threadTarget: null as {
    readonly threadId: string;
    readonly isRemote: boolean;
    readonly peerId: string | null;
    readonly machineName: string | null;
    readonly remotePreviewSupported: boolean;
  } | null,
  bridgeState: {
    overlay: "streaming" as Goat2LiveViewOverlayReason,
    errorDetail: null as string | null,
    controller: "unclaimed" as "unclaimed" | "agent" | "you" | "another-viewer",
    canOperate: true,
    controlPending: false,
  },
  bridgeCalls: [] as Array<{
    readonly threadId: string;
    readonly surface: string;
    readonly active: boolean;
    readonly canOperate: boolean;
    readonly onDisconnected?: () => void;
  }>,
  injectedScripts: [] as Array<string>,
  lastWebViewAllowsPiP: null as boolean | null,
  appBarActions: [] as ReadonlyArray<{ readonly accessibilityLabel?: string }>,
  takeControl: vi.fn(),
  releaseControl: vi.fn(),
  handleBridgeInput: vi.fn(),
  flushToWebView: vi.fn(),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", isPad: false },
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly accessibilityLabel?: string;
    readonly className?: string;
    readonly disabled?: boolean;
    readonly onPress?: () => void;
  }) =>
    createElement(
      "button",
      {
        type: "button",
        "aria-label": props.accessibilityLabel,
        className: props.className,
        disabled: props.disabled,
        onClick: props.onPress,
      },
      props.children,
    ),
  TextInput: () => createElement("input", { "data-testid": "forbidden-address-input" }),
  View: (props: { readonly children?: ReactNode; readonly className?: string }) =>
    createElement("div", { className: props.className }, props.children),
}));

vi.mock("react-native-webview", () => ({
  WebView: forwardRef(function MockWebView(
    props: {
      readonly testID?: string;
      readonly allowsPictureInPictureMediaPlayback?: boolean;
    },
    ref,
  ) {
    mocks.lastWebViewAllowsPiP = props.allowsPictureInPictureMediaPlayback ?? null;
    useImperativeHandle(ref, () => ({
      injectJavaScript: (script: string) => {
        mocks.injectedScripts.push(script);
      },
    }));
    return createElement("div", { "data-testid": props.testID ?? "live-view-webview" });
  }),
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 44, right: 0, bottom: 34, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => mocks.focused,
  useNavigation: () => ({ goBack: vi.fn() }),
}));

vi.mock("@react-navigation/native-stack", () => ({
  createNativeStackNavigator: () => ({
    Navigator: (props: { readonly children?: ReactNode }) =>
      createElement("div", null, props.children),
    Screen: (props: { readonly children: () => ReactNode }) =>
      createElement("div", null, props.children()),
  }),
}));

vi.mock("@goat/mobile-preview-stream", () => ({
  default: "window.GoatPreviewStream={start(){},receive(){},pictureInPicture(){},stop(){}};",
}));

vi.mock("expo-clipboard", () => ({
  getStringAsync: vi.fn(async () => "pasted text"),
}));

vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => (template: string, vars?: Record<string, string>) =>
    vars
      ? template.replace(/\{(\w+)\}/g, (_, key: string) => vars[key] ?? "")
      : template,
}));

vi.mock("../../lib/appState", () => ({
  useAppForeground: () => mocks.foreground,
}));

vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: {
    readonly title?: string;
    readonly actions?: ReadonlyArray<{ readonly accessibilityLabel?: string }>;
  }) => {
    mocks.appBarActions = props.actions ?? [];
    return createElement("header", { "data-testid": "app-bar" }, props.title);
  },
}));

vi.mock("../../components/ui/SheetHeader", () => ({
  SheetHeader: (props: { readonly title: string; readonly accessibilityLabel?: string }) =>
    createElement(
      "div",
      { "data-testid": "sheet-header", "aria-label": props.accessibilityLabel },
      props.title,
    ),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => createElement("span", { "data-testid": "spinner" }),
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { readonly name: string }) =>
    createElement("span", { "data-symbol": props.name }),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) =>
    createElement("span", null, props.children),
}));

vi.mock("../../components/ui/Button", () => ({
  Button: (props: {
    readonly label: string;
    readonly disabled?: boolean;
    readonly onPress?: () => void;
  }) =>
    createElement(
      "button",
      { type: "button", disabled: props.disabled, onClick: props.onPress },
      props.label,
    ),
}));

vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: () => null,
}));

vi.mock("../../components/ui/Dialog", () => ({
  alert: vi.fn(),
}));

vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => null,
}));

vi.mock("../../state/preview", () => ({
  useThreadServerBrowserTabs: () => ({ tabs: [], loaded: true }),
}));

vi.mock("../../state/session", () => ({
  usePreparedConnection: () => ({ _tag: "None" }),
}));

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: {
      "--color-icon": "#ffffff",
      "--color-sheet-solid": "#111111",
    },
  }),
}));

vi.mock("../../state/goat2PhoneCapabilities", () => ({
  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES: "browser_preview_frames",
  GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES: "preview_frames",
  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL: "live_view_control",
  GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL: "desktop_live_view_control",
  hasGoat2PhoneCapability: (caps: ReadonlyArray<string>, cap: string) => caps.includes(cap),
  useGoat2PhoneCapabilities: () => mocks.phoneCaps,
}));

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {},
}));

vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {},
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));

vi.mock("./BrowserTabMenu", () => ({
  BrowserTabMenu: () => null,
}));

vi.mock("./PreviewStreamWebView", () => ({
  PreviewStreamWebView: () => null,
}));

vi.mock("./useGoat2LiveViewBridge", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./useGoat2LiveViewBridge")>();
  return {
    ...actual,
    useGoat2LiveViewThreadTarget: () => mocks.threadTarget,
    useGoat2LiveViewBridge: (options: {
      readonly threadId: string;
      readonly surface: string;
      readonly active: boolean;
      readonly canOperate: boolean;
      readonly onDisconnected?: () => void;
    }) => {
      mocks.bridgeCalls.push(options);
      return {
        overlay: mocks.bridgeState.overlay,
        errorDetail: mocks.bridgeState.errorDetail,
        control: {
          controller: mocks.bridgeState.controller,
          canOperate: options.canOperate && mocks.bridgeState.canOperate,
          generation: 1,
          dialog: null,
        },
        controlPending: mocks.bridgeState.controlPending,
        handleBridgeInput: mocks.handleBridgeInput,
        takeControl: mocks.takeControl,
        releaseControl: mocks.releaseControl,
        flushToWebView: mocks.flushToWebView,
      };
    },
  };
});

import { BrowserPreviewRouteScreen } from "./BrowserPreviewRouteScreen";

describe("BrowserPreviewRouteScreen (GOAT 2 live view)", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    mocks.focused = true;
    mocks.foreground = true;
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["browser_preview_frames", "live_view_control"],
    };
    mocks.threadTarget = null;
    mocks.bridgeState = {
      overlay: "streaming",
      errorDetail: null,
      controller: "unclaimed",
      canOperate: true,
      controlPending: false,
    };
    mocks.bridgeCalls.length = 0;
    mocks.injectedScripts.length = 0;
    mocks.lastWebViewAllowsPiP = null;
    mocks.appBarActions = [];
    mocks.takeControl.mockReset();
    mocks.releaseControl.mockReset();
    mocks.handleBridgeInput.mockReset();
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("enforces Rule 6 (no URL/title/address bar), Rule 4 (>=44px Give back), and stops WebView on unmount", () => {
    mocks.bridgeState.controller = "you";
    act(() => {
      root.render(
        createElement(BrowserPreviewRouteScreen, {
          route: {
            params: {
              environmentId: "env-local",
              threadId: "thr_local_browser",
              surface: "browser",
            },
          },
        } as never),
      );
    });

    expect(container.textContent).toContain("Browser");
    expect(container.textContent).toContain("in GOAT browser");
    expect(container.textContent).not.toContain("http://");
    expect(container.textContent).not.toContain("https://");
    expect(container.querySelector('[data-testid="forbidden-address-input"]')).toBeNull();
    expect(mocks.lastWebViewAllowsPiP).toBe(true);

    // Persistent Rule 4 takeover state + >= 44px Give back button
    expect(container.textContent).toContain("You are controlling");
    const giveBack = container.querySelector('button[aria-label="Give back"]');
    expect(giveBack).not.toBeNull();
    expect(giveBack?.className).toContain("min-h-[44px]");

    act(() => {
      giveBack?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(mocks.releaseControl).toHaveBeenCalledTimes(1);

    // Browser action bar (Back / Forward / Reload / Paste) while controlling
    expect(container.querySelector('button[aria-label="Back"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Forward"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Reload page"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Paste"]')).not.toBeNull();

    // Unmount runs useLayoutEffect stop() injection before React nulls webViewRef
    act(() => {
      root.unmount();
    });
    expect(mocks.injectedScripts).toContain("window.GoatPreviewStream?.stop(); true;");
    root = createRoot(container);
  });

  it("enforces Rule 4: backgrounding a local thread revokes canOperate immediately", () => {
    const renderLocal = () =>
      createElement(BrowserPreviewRouteScreen, {
        route: {
          params: {
            environmentId: "env-local",
            threadId: "thr_local_bg",
            surface: "browser",
          },
        },
      } as never);

    act(() => {
      root.render(renderLocal());
    });
    expect(mocks.bridgeCalls[mocks.bridgeCalls.length - 1]?.canOperate).toBe(true);

    mocks.foreground = false;
    act(() => {
      root.render(renderLocal());
    });
    expect(mocks.bridgeCalls[mocks.bridgeCalls.length - 1]?.canOperate).toBe(false);
  });

  it("enforces Rule 5: remote thread defaults masked (0 subs, no PiP), re-masks on disconnect, background, and thread switch", () => {
    mocks.threadTarget = {
      threadId: "goat2-remote:peer-mac:thr_99",
      isRemote: true,
      peerId: "peer-mac",
      machineName: "Mac Studio",
      remotePreviewSupported: true,
    };

    const renderScreen = (threadId = "goat2-remote:peer-mac:thr_99") =>
      createElement(BrowserPreviewRouteScreen, {
        route: {
          params: {
            environmentId: "env-local",
            threadId,
            surface: "browser",
          },
        },
      } as never);

    act(() => {
      root.render(renderScreen());
    });

    // Masked initially: 0 bridge subscriptions!
    expect(mocks.bridgeCalls).toHaveLength(0);
    expect(container.textContent).toContain("Live view on Mac Studio");
    expect(container.textContent).toContain(
      "Nothing streams from this machine until you open live view.",
    );

    const openBtn = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "Open live view",
    );
    expect(openBtn).toBeDefined();

    // Tapping "Open live view" activates bridge with PiP banned (Rule 5) and machine subtitle (Rule 6)
    act(() => {
      openBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(mocks.bridgeCalls.length).toBeGreaterThan(0);
    const latest = mocks.bridgeCalls[mocks.bridgeCalls.length - 1];
    expect(latest?.active).toBe(true);
    expect(mocks.lastWebViewAllowsPiP).toBe(false);
    expect(mocks.appBarActions).toHaveLength(0);
    expect(container.textContent).toContain("in GOAT browser · Mac Studio");

    // Switching to another remote thread immediately re-masks
    act(() => {
      root.render(renderScreen("goat2-remote:peer-mac:thr_100"));
    });
    expect(container.textContent).toContain("Open live view");

    // Open again, then host disconnect immediately re-masks
    const reopen1 = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "Open live view",
    );
    act(() => {
      reopen1?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    const activeCall = mocks.bridgeCalls[mocks.bridgeCalls.length - 1];
    act(() => {
      activeCall?.onDisconnected?.();
    });
    expect(container.textContent).toContain("Open live view");

    // Open again, then app backgrounding re-masks
    const reopen2 = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "Open live view",
    );
    act(() => {
      reopen2?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(container.textContent).not.toContain("Open live view");

    mocks.foreground = false;
    act(() => {
      root.render(renderScreen("goat2-remote:peer-mac:thr_100"));
    });
    expect(container.textContent).toContain("Open live view");
  });

  it("enforces Rule 1 privacy shield: hides controlling banner, browser toolbar, and PiP on Unavailable(private)", () => {
    mocks.bridgeState.overlay = "private";
    mocks.bridgeState.controller = "you";
    act(() => {
      root.render(
        createElement(BrowserPreviewRouteScreen, {
          route: {
            params: {
              environmentId: "env-local",
              threadId: "thr_private_tab",
              surface: "browser",
            },
          },
        } as never),
      );
    });

    expect(container.textContent).toContain("Hidden for privacy");
    expect(container.textContent).toContain("Sensitive content is hidden in live view.");
    expect(container.querySelector('[data-symbol="eye.slash"]')).not.toBeNull();
    // Rule 1 + Rule 4: never show controlling banner, toolbar, or PiP button over a privacy shield
    expect(container.textContent).not.toContain("You are controlling");
    expect(container.querySelector('button[aria-label="Back"]')).toBeNull();
    expect(mocks.appBarActions).toHaveLength(0);
    const takeBtn = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "Take control",
    );
    expect(takeBtn?.hasAttribute("disabled")).toBe(true);
  });

  it("keeps Take control disabled on surface=desktop when host lacks desktop_live_view_control", () => {
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["preview_frames", "browser_preview_frames", "live_view_control"],
    };
    act(() => {
      root.render(
        createElement(BrowserPreviewRouteScreen, {
          route: {
            params: {
              environmentId: "env-local",
              threadId: "thr_desktop_cua",
              surface: "desktop",
            },
          },
        } as never),
      );
    });

    const latest = mocks.bridgeCalls[mocks.bridgeCalls.length - 1];
    expect(latest?.canOperate).toBe(false);
    expect(mocks.lastWebViewAllowsPiP).toBe(false);
    expect(container.textContent).not.toContain("Take control");
  });

  it("enables S3+S4-CUA desktop takeover with Keyboard + Paste bar (no browser nav, no PiP) when desktop_live_view_control is advertised", () => {
    mocks.phoneCaps = {
      loaded: true,
      capabilities: ["preview_frames", "desktop_live_view_control"],
    };
    mocks.bridgeState.controller = "you";
    act(() => {
      root.render(
        createElement(BrowserPreviewRouteScreen, {
          route: {
            params: {
              environmentId: "env-local",
              threadId: "thr_desktop_cua_live",
              surface: "desktop",
            },
          },
        } as never),
      );
    });

    const latest = mocks.bridgeCalls[mocks.bridgeCalls.length - 1];
    expect(latest?.surface).toBe("desktop");
    expect(latest?.canOperate).toBe(true);
    expect(mocks.lastWebViewAllowsPiP).toBe(false);
    expect(container.textContent).toContain("Desktop");
    expect(container.textContent).toContain("Admitted app live view");
    expect(container.textContent).toContain("You are controlling");

    // >= 44px Give back + Keyboard + Paste; ZERO browser Back/Forward/Reload controls
    const giveBack = container.querySelector('button[aria-label="Give back"]');
    expect(giveBack?.className).toContain("min-h-[44px]");
    expect(container.querySelector('button[aria-label="Back"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Forward"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Reload page"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Paste"]')).not.toBeNull();

    const kbBtn = container.querySelector('button[aria-label="Keyboard"]');
    expect(kbBtn).not.toBeNull();
    expect(kbBtn?.className).toContain("min-h-[44px]");
    act(() => {
      kbBtn?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(mocks.injectedScripts).toContain("window.GoatPreviewStream?.focusKeyboard?.(); true;");
  });
});
