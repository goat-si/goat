// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  themeAppearance: "dark" as "light" | "dark",
  webViewMountCount: 0,
  reset() {
    this.themeAppearance = "dark";
    this.webViewMountCount = 0;
  },
}));

type BoxProps = {
  readonly children?: ReactNode;
  readonly style?: Record<string, unknown>;
  readonly className?: string;
  readonly onPress?: () => void;
  readonly onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
  readonly accessibilityLabel?: string;
  readonly accessibilityRole?: string;
  readonly accessibilityState?: { readonly selected?: boolean };
};

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  PixelRatio: { getFontScale: () => 1 },
  View: ({ children, style, className, accessibilityLabel, accessibilityRole }: BoxProps) => (
    <div
      role={accessibilityRole}
      aria-label={accessibilityLabel}
      className={className}
      style={style as React.CSSProperties}
    >
      {children}
    </div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    accessibilityState,
    className,
    style,
  }: BoxProps) => (
    <button
      type="button"
      aria-label={accessibilityLabel}
      aria-pressed={accessibilityState?.selected}
      className={className}
      style={style as React.CSSProperties}
      onClick={onPress}
    >
      {children}
    </button>
  ),
}));

vi.mock("react-native-webview", () => ({
  WebView: () => {
    harness.webViewMountCount += 1;
    return <div data-testid="unexpected-webview" />;
  },
}));

vi.mock("react-native-svg", () => ({
  Svg: ({
    children,
    width,
    height,
    viewBox,
    accessibilityLabel,
  }: {
    readonly children?: ReactNode;
    readonly width?: number;
    readonly height?: number;
    readonly viewBox?: string;
    readonly accessibilityLabel?: string;
  }) => (
    <svg
      data-testid="native-chart-svg"
      width={width}
      height={height}
      viewBox={viewBox}
      aria-label={accessibilityLabel}
    >
      {children}
    </svg>
  ),
  G: ({ children }: { readonly children?: ReactNode }) => <g>{children}</g>,
  Rect: ({
    onPress,
    x,
    y,
    width,
    height,
    rx,
    fill,
    fillOpacity,
  }: {
    readonly onPress?: () => void;
    readonly x?: number;
    readonly y?: number;
    readonly width?: number;
    readonly height?: number;
    readonly rx?: number;
    readonly fill?: string;
    readonly fillOpacity?: number;
  }) => (
    <rect
      x={x}
      y={y}
      width={width}
      height={height}
      rx={rx}
      fill={fill}
      fillOpacity={fillOpacity}
      data-hit={onPress ? "1" : undefined}
      onClick={onPress}
    />
  ),
  Path: ({
    onPress,
    d,
    fill,
    stroke,
  }: {
    readonly onPress?: () => void;
    readonly d?: string;
    readonly fill?: string;
    readonly stroke?: string;
  }) => (
    <path
      d={d}
      fill={fill}
      stroke={stroke}
      data-slice-hit={onPress ? "1" : undefined}
      onClick={onPress}
    />
  ),
  Circle: ({
    cx,
    cy,
    r,
    fill,
  }: {
    readonly cx?: number;
    readonly cy?: number;
    readonly r?: number;
    readonly fill?: string;
  }) => <circle cx={cx} cy={cy} r={r} fill={fill} />,
  Line: ({
    x1,
    y1,
    x2,
    y2,
    stroke,
  }: {
    readonly x1?: number;
    readonly y1?: number;
    readonly x2?: number;
    readonly y2?: number;
    readonly stroke?: string;
  }) => <line x1={x1} y1={y1} x2={x2} y2={y2} stroke={stroke} />,
  Text: ({
    children,
    x,
    y,
    fill,
  }: {
    readonly children?: ReactNode;
    readonly x?: number;
    readonly y?: number;
    readonly fill?: string;
  }) => (
    <text x={x} y={y} fill={fill}>
      {children}
    </text>
  ),
}));

vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, className }: { readonly children?: ReactNode; readonly className?: string }) => (
    <span className={className}>{children}</span>
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ label, onPress }: { readonly label: string; readonly onPress?: () => void }) => (
    <button type="button" onClick={onPress}>
      {label}
    </button>
  ),
}));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: ({ markdown }: { readonly markdown: string }) => (
    <div data-testid="selectable-markdown">{markdown}</div>
  ),
}));
vi.mock("./thread-work-log", () => ({ ThreadDisclosureChevron: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", async () => {
  const { getMobileThemeVariables } = await import("../../lib/mobileTheme");
  return {
    useAppearancePreferences: () => ({
      themeId: "goat-chat",
      themeAppearance: harness.themeAppearance,
      themeVariables: getMobileThemeVariables("goat-chat", harness.themeAppearance),
      systemColorsActive: false,
    }),
  };
});

import { computeChartHeight, parseChartJson } from "@goat2/shared/chartJson";
import { AssistantMarkdownBlocks, splitLiveVisualBlocks } from "./AssistantMarkdownBlocks";
import { NATIVE_CHART_SKELETON_HEIGHT, NativeChartCard } from "./NativeChartCard";
import { mobileWidgetWebViewLru } from "./widgetWebViewLru";

describe("splitLiveVisualBlocks with chart-json", () => {
  it("splits streaming unclosed and closed chart-json fences while ignoring nested examples", () => {
    const streaming = 'Summary:\n```chart-json title="Q4 Revenue"\n{"type":"bar","labels":["Q1","Q2"],"values":[10,20';
    expect(splitLiveVisualBlocks(streaming, true)).toEqual([
      { kind: "markdown", markdown: "Summary:\n", sourceOffset: 0 },
      {
        kind: "chart-json",
        rawJson: '{"type":"bar","labels":["Q1","Q2"],"values":[10,20',
        title: "Q4 Revenue",
        closed: false,
        isFinal: false,
        sourceOffset: 9,
      },
    ]);

    const nested = '````markdown\n```chart-json\n{"type":"bar","values":[1,2]}\n```\n````';
    expect(splitLiveVisualBlocks(nested, false)).toEqual([
      { kind: "markdown", markdown: nested, sourceOffset: 0 },
    ]);
  });
});

describe("NativeChartCard (0 WebView, 0 LRU slot, all 8 chart types)", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.reset();
    mobileWidgetWebViewLru.reset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  const allEightCharts: ReadonlyArray<{ readonly name: string; readonly json: string; readonly selector: string }> = [
    {
      name: "bar",
      json: JSON.stringify({ type: "bar", title: "Bar", labels: ["A", "B"], values: [12, 24] }),
      selector: "rect:not([data-hit='1'])",
    },
    {
      name: "grouped-bar",
      json: JSON.stringify({
        type: "grouped-bar",
        title: "Grouped",
        labels: ["Q1", "Q2"],
        series: [
          { name: "iOS", values: [10, 20] },
          { name: "Android", values: [15, 25] },
        ],
      }),
      selector: "rect:not([data-hit='1'])",
    },
    {
      name: "stacked-bar",
      json: JSON.stringify({
        type: "stacked-bar",
        title: "Stacked",
        labels: ["Q1", "Q2"],
        series: [
          { name: "Core", values: [10, 20] },
          { name: "Add-ons", values: [5, 8] },
        ],
      }),
      selector: "rect:not([data-hit='1'])",
    },
    {
      name: "line",
      json: JSON.stringify({
        type: "line",
        title: "Line",
        labels: ["Jan", "Feb", "Mar"],
        values: [4, 9, 13],
      }),
      selector: "path",
    },
    {
      name: "area",
      json: JSON.stringify({
        type: "area",
        title: "Area",
        labels: ["Jan", "Feb", "Mar"],
        values: [4, 9, 13],
      }),
      selector: "path",
    },
    {
      name: "pie",
      json: JSON.stringify({
        type: "pie",
        title: "Pie",
        labels: ["Web", "iOS", "Android"],
        values: [50, 30, 20],
      }),
      selector: "path[data-slice-hit='1']",
    },
    {
      name: "donut",
      json: JSON.stringify({
        type: "donut",
        title: "Donut",
        labels: ["Pass", "Fail"],
        values: [92, 8],
      }),
      selector: "path[data-slice-hit='1']",
    },
    {
      name: "scatter",
      json: JSON.stringify({
        type: "scatter",
        title: "Scatter",
        series: [
          {
            name: "Latency",
            points: [
              { x: 1, y: 12, label: "P50" },
              { x: 2, y: 28, label: "P95" },
            ],
          },
        ],
      }),
      selector: "circle",
    },
  ];

  for (const fixture of allEightCharts) {
    it(`renders ${fixture.name} natively via react-native-svg with deterministic height and 0 WebViews`, async () => {
      const parsed = parseChartJson(fixture.json, { streaming: false });
      expect(parsed.ok).toBe(true);
      const expectedHeight = parsed.ok ? computeChartHeight(parsed.spec) : 240;

      await act(async () =>
        root.render(<NativeChartCard rawJson={fixture.json} isFinal={true} />),
      );

      const svg = container.querySelector('[data-testid="native-chart-svg"]');
      expect(svg).not.toBeNull();
      expect(svg?.getAttribute("height")).toBe(String(expectedHeight));
      expect(svg?.querySelectorAll(fixture.selector).length).toBeGreaterThan(0);
      expect(harness.webViewMountCount).toBe(0);
      expect(mobileWidgetWebViewLru.getActiveCount()).toBe(0);
    });
  }

  it("mounts NativeChartCard inside AssistantMarkdownBlocks with 0 WebViews and 0 LRU slots", async () => {
    const markdown = [
      "Revenue overview:",
      "",
      '```chart-json title="Quarterly ARR"',
      '{"type":"bar","labels":["Q1","Q2","Q3"],"values":[120,180,240],"unit":"$"}',
      "```",
    ].join("\n");

    await act(async () =>
      root.render(
        <AssistantMarkdownBlocks
          markdown={markdown}
          streaming={false}
          iconSubtleColor="#888"
          markdownStyles={{ nativeTextStyle: {} as never }}
          linkHandlers={{
            onLinkPress: () => {},
            fileContextMenu: () => undefined,
            onFileContextMenuAction: () => {},
          }}
          renderImage={() => null}
        />,
      ),
    );
    // Allow React.lazy import of NativeChartCard to settle.
    await act(async () => {
      await Promise.resolve();
    });

    expect(container.querySelector('[data-testid="native-chart-svg"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="unexpected-webview"]')).toBeNull();
    expect(harness.webViewMountCount).toBe(0);
    expect(mobileWidgetWebViewLru.getActiveCount()).toBe(0);
  });

  it("renders fixed 240px skeleton before first valid frame, holds last valid spec during partial-JSON streaming, and falls back to code on invalid final JSON", async () => {
    // 1. Early unreadable streaming chunk -> fixed 240px skeleton
    await act(async () =>
      root.render(<NativeChartCard rawJson='{"type":"bar"' isFinal={false} title="Live Metrics" />),
    );
    expect(container.textContent).toContain("Preparing chart...");
    const skeletonBox = Array.from(container.querySelectorAll("div")).find(
      (el) => el.style.height === `${NATIVE_CHART_SKELETON_HEIGHT}px`,
    );
    expect(skeletonBox).toBeDefined();

    // 2. Partial JSON with enough data -> repaired & rendered natively
    await act(async () =>
      root.render(
        <NativeChartCard
          rawJson='{"type":"bar","title":"Live Metrics","labels":["A","B"],"values":[10,20'
          isFinal={false}
        />,
      ),
    );
    expect(container.querySelector('[data-testid="native-chart-svg"]')).not.toBeNull();
    expect(container.querySelectorAll("rect:not([data-hit='1'])").length).toBe(2);

    // 3. Unparseable mid-token frame -> holds last valid spec (zero flicker!)
    await act(async () =>
      root.render(<NativeChartCard rawJson="not-json-yet" isFinal={false} />),
    );
    expect(container.querySelector('[data-testid="native-chart-svg"]')).not.toBeNull();
    expect(container.querySelectorAll("rect:not([data-hit='1'])").length).toBe(2);

    // 4. Invalid final JSON -> clean fallback code block
    const fallbackRender = vi.fn((code: string) => <pre data-testid="custom-fallback">{code}</pre>);
    await act(async () =>
      root.render(
        <NativeChartCard rawJson="{broken json" isFinal={true} renderFallback={fallbackRender} />,
      ),
    );
    expect(fallbackRender).toHaveBeenCalledWith("{broken json");
    expect(container.querySelector('[data-testid="custom-fallback"]')?.textContent).toBe(
      "{broken json",
    );
    expect(container.querySelector('[data-testid="native-chart-svg"]')).toBeNull();
  });

  it("supports touch tap readout and >= 44px legend series toggle in dark & light themes", async () => {
    const spec = JSON.stringify({
      type: "grouped-bar",
      title: "Mobile Adoption",
      labels: ["Jan", "Feb"],
      series: [
        { name: "iOS", values: [40, 65] },
        { name: "Android", values: [30, 55] },
      ],
    });

    harness.themeAppearance = "dark";
    await act(async () => root.render(<NativeChartCard rawJson={spec} isFinal={true} />));

    // Initially 4 bars (2 series x 2 points)
    expect(container.querySelectorAll("rect:not([data-hit='1'])").length).toBe(4);
    const darkFirstBarFill = container.querySelector("rect:not([data-hit='1'])")?.getAttribute("fill");

    // Tap first hit target -> displays readout for Jan (iOS: 40, Android: 30)
    const hitTargets = container.querySelectorAll("rect[data-hit='1']");
    expect(hitTargets.length).toBe(2);
    await act(async () => {
      hitTargets[0]?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(container.textContent).toContain("Jan");
    expect(container.textContent).toContain("iOS: 40");
    expect(container.textContent).toContain("Android: 30");

    // Legend buttons enforce >= 44px touch target (`min-h-11`) and toggle series visibility
    const iosLegendBtn = container.querySelector(
      'button[aria-label="Toggle iOS"]',
    ) as HTMLButtonElement | null;
    expect(iosLegendBtn).not.toBeNull();
    expect(iosLegendBtn?.className).toContain("min-h-11");

    await act(async () => iosLegendBtn?.click());
    expect(container.querySelectorAll("rect:not([data-hit='1'])").length).toBe(2);

    // Toggle back on -> restores all 4 bars
    await act(async () => iosLegendBtn?.click());
    expect(container.querySelectorAll("rect:not([data-hit='1'])").length).toBe(4);

    // Switch to light theme -> re-resolves theme palette cleanly
    harness.themeAppearance = "light";
    await act(async () => root.render(<NativeChartCard rawJson={spec} isFinal={true} />));
    const lightFirstBarFill = container.querySelector("rect:not([data-hit='1'])")?.getAttribute("fill");
    expect(lightFirstBarFill).toBeTruthy();
    expect(darkFirstBarFill).toBeTruthy();
  });
});
