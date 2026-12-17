// @vitest-environment jsdom
import { act, useLayoutEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { NativeLayoutMetrics } from "../lib/reserved-regions";

const harness = vi.hoisted(() => ({
  platform: "ios" as "ios" | "android",
  width: 820,
  height: 1180,
  metrics: null as NativeLayoutMetrics | null,
  nativeWorkspace: false,
  onHinge: null as null | ((hinge: unknown, windowHinge: unknown, feature: unknown) => void),
  observerMounts: 0,
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return harness.platform;
    },
    get isPad() {
      return harness.platform === "ios";
    },
  },
  useWindowDimensions: () => ({ width: harness.width, height: harness.height, scale: 2, fontScale: 1 }),
}));
vi.mock("react-native-safe-area-context", () => {
  const insets = { top: 0, bottom: 0, left: 0, right: 0 };
  return { useSafeAreaInsets: () => insets };
});
vi.mock("./native-layout-metrics", () => ({ useNativeLayoutMetrics: () => harness.metrics }));
vi.mock("./NativeWorkspaceColumns", () => ({
  nativeWorkspaceColumnsSupportedFor: () => harness.nativeWorkspace,
}));
vi.mock("./AndroidHingeObserver", async () => {
  const { useLayoutEffect: useMountEffect } = await import("react");
  return {
    AndroidHingeObserver: (props: { onChange: typeof harness.onHinge }) => {
      harness.onHinge = props.onChange;
      useMountEffect(() => {
        harness.observerMounts += 1;
      }, []);
      return null;
    },
  };
});

import { use } from "react";
import { deriveDetailFrame, deriveLivePillFrame, type AdaptiveViewport } from "../lib/adaptive-viewport";
import { WindowHingeContext } from "./window-hinge-context";
import {
  AdaptiveLayoutProvider,
  useAdaptiveViewport,
  useRegisterDetailFrame,
  useWindowDetailFrame,
} from "./AdaptiveLayoutProvider";

function iosMetrics(width: number, height: number, sizeClass: "compact" | "regular"): NativeLayoutMetrics {
  return {
    width,
    height,
    horizontalSizeClass: sizeClass,
    verticalBarEdge: "none",
    safeArea: { top: 0, bottom: 0, left: 0, right: 0 },
    reservedRegions: [],
  };
}

const counters = { detailMounts: 0, detailUnmounts: 0, mediaMounts: 0, mediaUnmounts: 0 };
let setDraft: (value: string) => void = () => {};
const seen: AdaptiveViewport[] = [];

/** Stands in for the selected thread: its draft lives in state, so a remount would lose it. */
function Detail(props: { readonly sidebarVisible: boolean }) {
  const [draft, update] = useState("");
  setDraft = update;
  const viewport = useAdaptiveViewport();
  if (viewport) seen.push(viewport);
  useLayoutEffect(() => {
    counters.detailMounts += 1;
    return () => {
      counters.detailUnmounts += 1;
    };
  }, []);
  useRegisterDetailFrame(viewport ? deriveDetailFrame({ viewport, sidebarVisible: props.sidebarVisible }) : null);
  return <textarea data-testid="draft" value={draft} readOnly />;
}

/** Stands in for the Live media peer, a sibling of the call UI that must survive resizes. */
function LiveMedia() {
  useLayoutEffect(() => {
    counters.mediaMounts += 1;
    return () => {
      counters.mediaUnmounts += 1;
    };
  }, []);
  return null;
}

let pill: ReturnType<typeof deriveLivePillFrame> | null = null;
let windowHinge: unknown = undefined;
function LiveOverlay() {
  const viewport = useAdaptiveViewport();
  const detail = useWindowDetailFrame();
  windowHinge = use(WindowHingeContext);
  pill = viewport ? deriveLivePillFrame({ viewport, detail }) : null;
  return <LiveMedia />;
}

function App(props: { readonly sidebarVisible?: boolean; readonly children?: ReactNode }) {
  return (
    <AdaptiveLayoutProvider>
      <Detail sidebarVisible={props.sidebarVisible ?? true} />
      <LiveOverlay />
      {props.children}
    </AdaptiveLayoutProvider>
  );
}

function resetCounters() {
  Object.assign(counters, { detailMounts: 0, detailUnmounts: 0, mediaMounts: 0, mediaUnmounts: 0 });
  seen.length = 0;
}

describe("AdaptiveLayoutProvider", () => {
  it("keeps the selected detail, its draft and the Live media mounted through iPad rotation and Stage Manager", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "ios";
    harness.nativeWorkspace = true;
    resetCounters();
    const container = document.createElement("div");
    const root = createRoot(container);
    const resize = (width: number, height: number, sizeClass: "compact" | "regular") => {
      harness.width = width;
      harness.height = height;
      harness.metrics = iosMetrics(width, height, sizeClass);
      act(() => root.render(<App />));
    };
    try {
      resize(820, 1180, "regular");
      act(() => setDraft("안녕하세요, unsent draft"));
      const classes: string[] = [];
      for (const [width, height, sizeClass] of [
        [1180, 820, "regular"],
        [430, 900, "compact"],
        [820, 1180, "regular"],
      ] as const) {
        resize(width, height, sizeClass);
        const viewport = seen.at(-1)!;
        classes.push(viewport.sizeClass + ":" + viewport.isSplitPane);
      }
      expect(classes).toEqual(["expanded:true", "compact:false", "medium:true"]);
      expect(container.querySelector("textarea")?.value).toBe("안녕하세요, unsent draft");
      expect(counters).toEqual({ detailMounts: 1, detailUnmounts: 0, mediaMounts: 1, mediaUnmounts: 0 });
      // The pill follows the registered detail (280 list + 540 detail at 820 wide).
      expect(pill).toMatchObject({ left: 280 + (540 - 340) / 2, width: 340 });
      expect(harness.observerMounts).toBe(0);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
    expect(counters.detailUnmounts).toBe(1);
    expect(counters.mediaUnmounts).toBe(1);
  });

  it("follows Fold and Duo hinge events on one Android observer without remounting anything", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "android";
    harness.metrics = null;
    harness.nativeWorkspace = false;
    harness.observerMounts = 0;
    resetCounters();
    const container = document.createElement("div");
    const root = createRoot(container);
    const render = (sidebarVisible = true) => act(() => root.render(<App sidebarVisible={sidebarVisible} />));
    const resize = (width: number, height: number, sidebarVisible = true) => {
      harness.width = width;
      harness.height = height;
      render(sidebarVisible);
    };
    try {
      resize(390, 844);
      act(() => setDraft("draft kept"));
      expect(seen.at(-1)!.layout.usesSplitView).toBe(false);

      resize(717, 841);
      expect([seen.at(-1)!.posture, seen.at(-1)!.layout.listPaneWidth]).toEqual(["flat", 212]);

      // An older native build reports only the legacy book hinge.
      act(() => harness.onHinge!({ x: 358, width: 0 }, { x: 358, width: 0 }, null));
      expect([seen.at(-1)!.posture, seen.at(-1)!.layout.listPaneWidth]).toEqual(["book", 306]);
      expect(windowHinge).toEqual({ x: 358, width: 0 });

      // Spanned on a dual-screen device: the new payload describes the FULL gap.
      harness.width = 1114;
      harness.height = 720;
      act(() =>
        harness.onHinge!({ x: 540, width: 34 }, { x: 540, width: 34 }, {
          bounds: { x: 540, y: 0, width: 34, height: 720 },
          axis: "vertical",
          state: "flat",
          isSeparating: true,
          occlusionType: "full",
          windowWidth: 1114,
          windowHeight: 720,
        }),
      );
      render(false);
      const duo = seen.at(-1)!;
      expect([duo.posture, duo.layout.listPaneWidth, duo.layout.listPaneGap]).toEqual(["dual-screen", 468, 34]);
      // List hidden: the detail and the pill still start after the hinge.
      expect(pill!.left).toBeGreaterThanOrEqual(574);

      // A transient zero-sized frame keeps the last real window.
      harness.width = 0;
      harness.height = 0;
      render(false);
      expect([seen.at(-1)!.width, seen.at(-1)!.height]).toEqual([1114, 720]);

      // Back to the inner display: the Duo payload measured for 1114 wide is stale here and is ignored.
      resize(717, 841);
      expect(seen.at(-1)!.posture).toBe("flat");
      act(() => harness.onHinge!(null, null, null));
      resize(390, 844);
      expect(seen.at(-1)!.posture).toBe("flat");

      expect(container.querySelector("textarea")?.value).toBe("draft kept");
      expect(counters).toEqual({ detailMounts: 1, detailUnmounts: 0, mediaMounts: 1, mediaUnmounts: 0 });
      expect(harness.observerMounts).toBe(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("ignores a late cleanup from an older detail registration", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "ios";
    harness.width = 1366;
    harness.height = 1024;
    harness.metrics = iosMetrics(1366, 1024, "regular");
    harness.nativeWorkspace = true;
    let frame: ReturnType<typeof useWindowDetailFrame> = null;
    function Reader() {
      frame = useWindowDetailFrame();
      return null;
    }
    function Register(props: { readonly x: number }) {
      useRegisterDetailFrame({ x: props.x, y: 0, width: 100, height: 100 });
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() =>
        root.render(
          <AdaptiveLayoutProvider>
            <Register key="a" x={10} />
            <Register key="b" x={20} />
            <Reader />
          </AdaptiveLayoutProvider>,
        ),
      );
      expect(frame).toMatchObject({ x: 20 });
      act(() =>
        root.render(
          <AdaptiveLayoutProvider>
            <Register key="b" x={20} />
            <Reader />
          </AdaptiveLayoutProvider>,
        ),
      );
      expect(frame).toMatchObject({ x: 20 });
      act(() =>
        root.render(
          <AdaptiveLayoutProvider>
            <Reader />
          </AdaptiveLayoutProvider>,
        ),
      );
      expect(frame).toBeNull();
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
