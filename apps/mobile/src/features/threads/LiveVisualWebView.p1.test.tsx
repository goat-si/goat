// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, forwardRef, useImperativeHandle } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

interface MockWebViewProps {
  readonly source?: { readonly html?: string; readonly baseUrl?: string; readonly uri?: string };
  readonly originWhitelist?: ReadonlyArray<string>;
  readonly setSupportMultipleWindows?: boolean;
  readonly onLoadEnd?: () => void;
  readonly onContentProcessDidTerminate?: () => void;
  readonly onRenderProcessGone?: () => void;
}

interface MockWebViewInstance {
  readonly id: number;
  props: MockWebViewProps;
  readonly injectedScripts: string[];
  unmounted: boolean;
}

const harness = vi.hoisted(() => ({
  nextWebViewId: 1,
  webViews: [] as MockWebViewInstance[],
  reset() {
    this.nextWebViewId = 1;
    this.webViews = [];
  },
}));

type BoxProps = {
  readonly children?: ReactNode;
  readonly style?: Record<string, unknown>;
  readonly onPress?: () => void;
  readonly onTouchEnd?: () => void;
  readonly accessibilityLabel?: string;
  readonly accessibilityRole?: string;
};

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  PixelRatio: { getFontScale: () => 1 },
  AppState: {
    currentState: "active",
    addEventListener: () => ({ remove: () => {} }),
  },
  AccessibilityInfo: {
    isReduceMotionEnabled: async () => false,
    addEventListener: () => ({ remove: () => {} }),
  },
  Linking: { openURL: async () => {} },
  View: ({ children, style, accessibilityRole, onTouchEnd }: BoxProps) => (
    <div role={accessibilityRole} style={style as React.CSSProperties} onTouchEnd={onTouchEnd}>
      {children}
    </div>
  ),
  Pressable: ({ children, onPress, accessibilityLabel, style }: BoxProps) => (
    <button
      type="button"
      aria-label={accessibilityLabel}
      style={style as React.CSSProperties}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  Modal: ({ children, visible }: { readonly children?: ReactNode; readonly visible?: boolean }) =>
    visible ? <div>{children}</div> : null,
}));

vi.mock("react-native-webview", () => ({
  WebView: forwardRef<{ injectJavaScript: (script: string) => void }, MockWebViewProps>(
    function MockWebView(props, ref) {
      const instanceRef = { current: null as MockWebViewInstance | null };
      const existing = harness.webViews.find(
        (candidate) => candidate.props.source === props.source && !candidate.unmounted,
      );
      if (existing) {
        existing.props = props;
        instanceRef.current = existing;
      } else {
        const created: MockWebViewInstance = {
          id: harness.nextWebViewId++,
          props,
          injectedScripts: [],
          unmounted: false,
        };
        harness.webViews.push(created);
        instanceRef.current = created;
      }

      useImperativeHandle(ref, () => ({
        injectJavaScript: (script: string) => {
          instanceRef.current?.injectedScripts.push(script);
        },
      }));

      return <div data-testid="mock-webview" data-webview-id={instanceRef.current.id} />;
    },
  ),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => null,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", async () => {
  const { getMobileThemeVariables } = await import("../../lib/mobileTheme");
  return {
    useAppearancePreferences: () => ({
      themeId: "goat-chat",
      themeAppearance: "dark" as const,
      themeVariables: getMobileThemeVariables("goat-chat", "dark"),
      systemColorsActive: false,
    }),
  };
});

import { GOAT_VIZ_CHART_RUNTIME_JS } from "@goat/shared/vizChartRuntime";
import {
  buildLiveVisualBootstrapShell,
  buildLiveVisualPatchScript,
  generateBridgeSecret,
  LIVE_VISUAL_CSP,
  LIVE_VISUAL_ORIGIN_WHITELIST,
  LiveVisualWebView,
} from "./LiveVisualWebView";
import { createWidgetWebViewLruPool } from "./widgetWebViewLru";

describe("LiveVisualWebView P1 lazy offline chart runtime & CDN strip", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.reset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("injects 0 bytes of chart runtime for non-chart live-html widgets and preserves strict security invariants", async () => {
    const pool = createWidgetWebViewLruPool();
    await act(async () =>
      root.render(
        <LiveVisualWebView
          id="non-chart-1"
          html='<div class="card"><h3>Plain Widget</h3><p>No charts here.</p></div>'
          isFinal={true}
          title="Plain"
          pool={pool}
        />,
      ),
    );

    expect(harness.webViews).toHaveLength(1);
    const view = harness.webViews[0]!;
    expect(view.props.originWhitelist).toEqual(["about:blank"]);
    expect(view.props.originWhitelist).toEqual([...LIVE_VISUAL_ORIGIN_WHITELIST]);
    expect(view.props.setSupportMultipleWindows).toBe(true);

    await act(async () => view.props.onLoadEnd?.());
    // Flush any microtasks to ensure no async runtime injection happens either.
    await act(async () => {
      await Promise.resolve();
    });

    const patchScripts = view.injectedScripts.filter((script) => script.includes("__goatVizPatch"));
    expect(patchScripts.length).toBe(1);
    expect(patchScripts[0]).not.toContain('"runtimeJs"');
    expect(patchScripts[0]).not.toContain("GoatViz");

    // Verify CSP zero-egress & zero unsafe-eval / allow-same-origin
    expect(LIVE_VISUAL_CSP).toContain("default-src 'none'");
    expect(LIVE_VISUAL_CSP).not.toContain("allow-same-origin");
    expect(LIVE_VISUAL_CSP).not.toContain("unsafe-eval");
    expect(LIVE_VISUAL_CSP).not.toContain("https:");
  });

  it("strips external Chart.js CDN script tags and lazily injects offline runtime once on isFinal (and re-injects after crash recovery)", async () => {
    const pool = createWidgetWebViewLruPool();
    const chartHtml = [
      '<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.0/dist/chart.umd.min.js"></script>',
      '<canvas id="c"></canvas>',
      '<script>new Chart(document.getElementById("c"), { type: "bar", data: { labels: ["A"], datasets: [{ data: [1] }] } });</script>',
    ].join("");

    // 1. Streaming chunk (!isFinal): 0 bytes of runtimeJs injected
    await act(async () =>
      root.render(
        <LiveVisualWebView
          id="chart-1"
          html={chartHtml}
          isFinal={false}
          title="Revenue Chart"
          pool={pool}
        />,
      ),
    );
    const view = harness.webViews[0]!;
    await act(async () => view.props.onLoadEnd?.());
    const streamPatches = view.injectedScripts.filter((script) => script.includes("__goatVizPatch"));
    expect(streamPatches.length).toBe(1);
    expect(streamPatches[0]).not.toContain('"runtimeJs"');

    // 2. Final chunk (isFinal=true): strips CDN <script src=...> and injects offline runtimeJs
    await act(async () =>
      root.render(
        <LiveVisualWebView
          id="chart-1"
          html={chartHtml}
          isFinal={true}
          title="Revenue Chart"
          pool={pool}
        />,
      ),
    );
    await act(async () => {
      await Promise.resolve();
    });

    const finalPatches = view.injectedScripts.filter(
      (script) => script.includes("__goatVizPatch") && script.includes('"isFinal":true'),
    );
    expect(finalPatches.length).toBe(1);
    expect(finalPatches[0]).not.toContain("cdn.jsdelivr.net/npm/chart.js");
    expect(finalPatches[0]).toContain('"runtimeJs"');
    expect(finalPatches[0]).toContain("GoatViz");

    // 3. Crash recovery (iOS onContentProcessDidTerminate) remounts fresh WebView & re-injects runtimeJs
    view.unmounted = true;
    await act(async () => view.props.onContentProcessDidTerminate?.());
    const recovered = harness.webViews.at(-1)!;
    expect(recovered.id).not.toBe(view.id);
    await act(async () => recovered.props.onLoadEnd?.());
    await act(async () => {
      await Promise.resolve();
    });
    const recoveredPatch = recovered.injectedScripts.find((s) => s.includes("__goatVizPatch"));
    expect(recoveredPatch).toBeDefined();
    expect(recoveredPatch).toContain('"runtimeJs"');
    expect(recoveredPatch).not.toContain("cdn.jsdelivr.net/npm/chart.js");
  });

  it("executes runtimeJs once before pendingScripts inside the sealed bootstrap shell with zero eval/new Function", () => {
    const secret = generateBridgeSecret();
    const shell = buildLiveVisualBootstrapShell(secret);
    expect(shell).not.toContain("eval(");
    expect(shell).not.toContain("new Function");
    expect(shell).not.toContain("MutationObserver");

    const iframe = document.createElement("iframe");
    document.body.appendChild(iframe);
    try {
      const win = iframe.contentWindow as Window & {
        ReactNativeWebView?: { postMessage: (msg: string) => void };
        __goatVizPatch?: (payload: {
          html: string;
          isFinal: boolean;
          seq: number;
          runtimeJs?: string;
        }) => void;
        __goatChartRuntimeLoaded?: boolean;
        GoatViz?: { icon: (name: string, size?: number) => string };
        Chart?: unknown;
        __order?: string[];
      };
      win.ReactNativeWebView = { postMessage: () => {} };
      win.document.open();
      win.document.write(shell);
      win.document.close();

      // Verify buildLiveVisualPatchScript omits runtimeJs when undefined
      const plainPatch = buildLiveVisualPatchScript({
        html: "<div>hi</div>",
        isFinal: true,
        seq: 1,
      });
      expect(plainPatch).not.toContain("runtimeJs");

      // Apply final patch with offline runtimeJs + widget script depending on window.GoatViz & window.Chart
      win.__goatVizPatch?.({
        html:
          '<div id="icon-host"></div>' +
          '<script>window.__order=[typeof window.Chart, typeof window.GoatViz];' +
          'document.getElementById("icon-host").innerHTML=window.GoatViz.icon("trending-up", 20);</script>',
        isFinal: true,
        seq: 1,
        runtimeJs: GOAT_VIZ_CHART_RUNTIME_JS,
      });

      expect(win.__goatChartRuntimeLoaded).toBe(true);
      expect(win.__order).toEqual(["function", "object"]);
      expect(win.document.querySelectorAll("script#goat-viz-chart-runtime").length).toBe(1);
      expect(win.document.getElementById("icon-host")?.innerHTML).toContain("<svg");

      // Repeated final patch must NOT inject a second runtime script
      win.__goatVizPatch?.({
        html: '<div id="icon-host">ok</div>',
        isFinal: true,
        seq: 2,
        runtimeJs: GOAT_VIZ_CHART_RUNTIME_JS,
      });
      expect(win.document.querySelectorAll("script#goat-viz-chart-runtime").length).toBe(1);
    } finally {
      iframe.remove();
    }
  });
});
