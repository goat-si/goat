// @vitest-environment jsdom
import { createRef, type ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AuthOrchestrationOperateScope, AuthOrchestrationReadScope, EnvironmentId } from "@goat2/contracts";

const mocks = vi.hoisted(() => ({
  isGoat2: true,
  canRead: true,
  readDenied: false,
  canOperate: true,
  phoneCaps: {
    loaded: true,
    capabilities: ["browser_preview_frames", "live_view_control"] as ReadonlyArray<string>,
  },
  webViewMounts: 0,
  previewStreamAccessCalls: 0,
  clipboardText: "pasted-from-phone",
  lastLiveViewParams: null as Record<string, unknown> | null,
  liveView: {
    frame: null as {
      readonly type: "frame";
      readonly seq: number;
      readonly width: number;
      readonly height: number;
      readonly viewportWidth: number;
      readonly viewportHeight: number;
      readonly mime: string;
      readonly data: string;
    } | null,
    unavailableReason: null as string | null,
    control: null as {
      readonly threadId: string;
      readonly surface: "browser" | "desktop";
      readonly tabId?: string;
      readonly controller: "you" | "agent" | "none" | "another-viewer";
      readonly canOperate: boolean;
      readonly generation: number;
    } | null,
    busy: false,
    errorMessage: null as string | null,
    takeControl: vi.fn(async () => ({ ok: true })),
    releaseControl: vi.fn(async () => ({ ok: true })),
    cancelAndReleaseControl: vi.fn(async () => ({ ok: true })),
    sendInput: vi.fn(async () => {}),
  },
  reset() {
    this.isGoat2 = true;
    this.canRead = true;
    this.readDenied = false;
    this.canOperate = true;
    this.phoneCaps = {
      loaded: true,
      capabilities: ["browser_preview_frames", "live_view_control"],
    };
    this.webViewMounts = 0;
    this.previewStreamAccessCalls = 0;
    this.clipboardText = "pasted-from-phone";
    this.lastLiveViewParams = null;
    this.liveView = {
      frame: {
        type: "frame",
        seq: 1,
        width: 800,
        height: 600,
        viewportWidth: 1440,
        viewportHeight: 900,
        mime: "image/jpeg",
        data: "AAECAw==",
      },
      unavailableReason: null,
      control: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "you",
        canOperate: true,
        generation: 1,
      },
      busy: false,
      errorMessage: null,
      takeControl: vi.fn(async () => ({ ok: true })),
      releaseControl: vi.fn(async () => ({ ok: true })),
      cancelAndReleaseControl: vi.fn(async () => ({ ok: true })),
      sendInput: vi.fn(async () => {}),
    };
  },
}));

vi.mock("@goat/mobile-preview-stream", () => ({ default: "" }));
vi.mock("expo-clipboard", () => ({
  getStringAsync: vi.fn(async () => mocks.clipboardText),
  setStringAsync: vi.fn(async () => {}),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Image: (props: { testID?: string; source?: { uri?: string } }) => (
    <img data-testid={props.testID} src={props.source?.uri} alt="" />
  ),
  Pressable: (props: { children?: ReactNode; onPress?: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.children}
    </button>
  ),
  TextInput: () => <input />,
}));
vi.mock("react-native-webview", () => ({
  WebView: () => {
    mocks.webViewMounts += 1;
    return <div data-testid="legacy-webview" />;
  },
}));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/PdfPreview", () => ({ PdfPreview: () => null }));
vi.mock("../../lib/attachmentDownload", () => ({ downloadAndShareAttachment: vi.fn() }));
vi.mock("../../lib/foreground-handoff", () => ({ beginForegroundHandoff: () => () => {} }));
vi.mock("../../state/preview", () => ({
  usePreviewStreamAccess: () => {
    mocks.previewStreamAccessCalls += 1;
    return { access: null, error: null, refresh: vi.fn(), retryAfter: vi.fn() };
  },
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({
  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES: "browser_preview_frames",
  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL: "live_view_control",
  hasGoat2PhoneCapability: (caps: ReadonlyArray<string>, cap: string) => caps.includes(cap),
  useGoat2PhoneCapabilities: () => mocks.phoneCaps,
}));
vi.mock("../../state/session", () => ({
  useEnvironmentIsGoat2Pen: () => mocks.isGoat2,
  useEnvironmentScope: (_envId: unknown, scope: string) =>
    scope === AuthOrchestrationReadScope
      ? mocks.canRead
      : scope === AuthOrchestrationOperateScope
        ? mocks.canOperate
        : false,
  useEnvironmentScopeDenied: (_envId: unknown, scope: string) =>
    scope === AuthOrchestrationReadScope ? mocks.readDenied : false,
}));
vi.mock("./useGoat2LiveView", () => ({
  useGoat2LiveView: (params: Record<string, unknown>) => {
    mocks.lastLiveViewParams = params;
    return mocks.liveView;
  },
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));

import { PreviewStreamWebView, type PreviewStreamRef } from "./PreviewStreamWebView";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("PreviewStreamWebView GOAT 2 unification (FA-P0-3)", () => {
  beforeEach(() => {
    mocks.reset();
  });

  it("renders GOAT 2 live frames without requesting v1 stream tickets or mounting a WebView, and bridges imperative commands", async () => {
    const ref = createRef<PreviewStreamRef>();
    const onStreamingChange = vi.fn();
    const onViewport = vi.fn();
    const onControl = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <PreviewStreamWebView
          ref={ref}
          environmentId={EnvironmentId.make("env-goat2")}
          threadId="t-1"
          tabId="tab-1"
          interactive
          background="#000"
          onStreamingChange={onStreamingChange}
          onViewport={onViewport}
          onControl={onControl}
        />,
      );
    });

    expect(mocks.previewStreamAccessCalls).toBe(0);
    expect(mocks.webViewMounts).toBe(0);
    const img = container.querySelector('[data-testid="goat2-preview-stream-image"]') as HTMLImageElement | null;
    expect(img?.getAttribute("src")).toBe("data:image/jpeg;base64,AAECAw==");
    expect(onStreamingChange).toHaveBeenCalledWith(true);
    expect(onViewport).toHaveBeenCalledWith({ width: 1440, height: 900 });
    expect(onControl).toHaveBeenCalledWith(
      expect.objectContaining({ controller: "you", canOperate: true }),
    );

    await act(async () => {
      ref.current?.command({ type: "takeControl" });
      ref.current?.command({ type: "releaseControl" });
      ref.current?.command({ type: "reload" });
      ref.current?.command({ type: "history", delta: -1 });
      ref.current?.command({ type: "history", delta: 1 });
      ref.current?.command({ type: "text", text: "hello" });
      ref.current?.paste();
      await Promise.resolve();
    });

    expect(mocks.liveView.takeControl).toHaveBeenCalledTimes(1);
    expect(mocks.liveView.releaseControl).toHaveBeenCalledTimes(1);
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "reload" });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "history", direction: "back" });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "history", direction: "forward" });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "text", text: "hello" });
    expect(mocks.liveView.sendInput).toHaveBeenCalledWith({ type: "text", text: "pasted-from-phone" });

    act(() => root.unmount());
  });

  it("shows a masked unavailable notice when GOAT 2 live view reports person_in_control", () => {
    mocks.liveView = {
      ...mocks.liveView,
      frame: null,
      unavailableReason: "person_in_control",
    };
    const container = document.createElement("div");
    const root = createRoot(container);

    act(() => {
      root.render(
        <PreviewStreamWebView
          environmentId={EnvironmentId.make("env-goat2")}
          threadId="t-1"
          tabId="tab-1"
          interactive={false}
          background="#000"
        />,
      );
    });

    expect(
      container.querySelector('[data-testid="goat2-preview-stream-unavailable"]')?.textContent,
    ).toContain("A person is in control");
    expect(mocks.previewStreamAccessCalls).toBe(0);

    act(() => root.unmount());
  });

  it("maps anotherViewer controller accurately and shows honest copy for private, host_unsupported, permission_denied, and windowGone", () => {
    const onControl = vi.fn();
    mocks.liveView = {
      ...mocks.liveView,
      control: {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "anotherViewer" as never,
        canOperate: false,
        generation: 2,
      },
    };
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(
        <PreviewStreamWebView
          environmentId={EnvironmentId.make("env-goat2")}
          threadId="t-1"
          tabId="tab-1"
          interactive
          background="#000"
          onControl={onControl}
        />,
      );
    });
    expect(onControl).toHaveBeenCalledWith(
      expect.objectContaining({ controller: "another-viewer", canOperate: false }),
    );

    const reasonChecks: ReadonlyArray<readonly [string, string]> = [
      ["private", "Hidden for privacy while sensitive content is on screen."],
      ["host_unsupported", "Live browser view is not enabled on this host."],
      ["permission_denied", "This device does not have permission to view live frames."],
      ["windowGone", "This tab was closed."],
    ];
    for (const [reason, expected] of reasonChecks) {
      mocks.liveView = { ...mocks.liveView, frame: null, unavailableReason: reason };
      act(() => {
        root.render(
          <PreviewStreamWebView
            environmentId={EnvironmentId.make("env-goat2")}
            threadId="t-1"
            tabId="tab-1"
            interactive={false}
            background="#000"
          />,
        );
      });
      expect(
        container.querySelector('[data-testid="goat2-preview-stream-unavailable"]')?.textContent,
      ).toContain(expected);
    }

    act(() => root.unmount());
  });

  it("refuses imperative takeover/input/paste locally when operate scope or live_view_control is absent", async () => {
    mocks.canOperate = false;
    const ref = createRef<PreviewStreamRef>();
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(
        <PreviewStreamWebView
          ref={ref}
          environmentId={EnvironmentId.make("env-goat2")}
          threadId="t-1"
          tabId="tab-1"
          interactive
          background="#000"
        />,
      );
    });

    expect(mocks.lastLiveViewParams?.canControl).toBe(false);
    await act(async () => {
      ref.current?.command({ type: "takeControl" });
      ref.current?.command({ type: "reload" });
      ref.current?.command({ type: "text", text: "blocked" });
      ref.current?.paste();
      ref.current?.command({ type: "releaseControl" });
      await Promise.resolve();
    });

    expect(mocks.liveView.takeControl).not.toHaveBeenCalled();
    expect(mocks.liveView.sendInput).not.toHaveBeenCalled();
    expect(mocks.liveView.releaseControl).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
  });
});
