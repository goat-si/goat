import * as NodeVM from "node:vm";
import { describe, expect, it } from "vitest";
import {
  GOAT_VIZ_CHART_RUNTIME_JS,
  needsChartRuntime,
  rewriteExternalChartScripts,
} from "@goat2/client/viz-chart-runtime";

// The runtime's size budget (the header of packages/goat2-client/src/shared/vizChartRuntime.ts: <= 14 KB minified).
const GOAT_VIZ_CHART_RUNTIME_MAX_BYTES = 14_000;

describe("vizChartRuntime — signal gating, CDN script stripping & offline runtime invariants", () => {
  it("keeps GOAT_VIZ_CHART_RUNTIME_JS <= 14,000 UTF-8 bytes, valid JS, and free of banned constructs", () => {
    const bytes = new TextEncoder().encode(GOAT_VIZ_CHART_RUNTIME_JS).byteLength;
    expect(bytes).toBeGreaterThan(2_000);
    expect(bytes).toBeLessThanOrEqual(GOAT_VIZ_CHART_RUNTIME_MAX_BYTES);

    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toMatch(/\beval\s*\(/);
    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toMatch(/\bnew\s+Function\b/);
    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toContain("MutationObserver");
    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toContain("backdrop-filter");
    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toContain("will-change");
    expect(GOAT_VIZ_CHART_RUNTIME_JS).not.toMatch(/https?:\/\//);
    expect(GOAT_VIZ_CHART_RUNTIME_JS.toLowerCase()).not.toContain("</script");

    // Must parse cleanly as valid JavaScript
    expect(() => new Function(GOAT_VIZ_CHART_RUNTIME_JS)).not.toThrow();
  });

  it("triggers needsChartRuntime only on chart/GoatViz/CDN signals (zero false positives on plain HTML)", () => {
    expect(needsChartRuntime('<div class="card"><h3>KPI</h3><p>42</p></div>')).toBe(false);
    expect(needsChartRuntime("<svg viewBox='0 0 100 100'><circle cx='50' cy='50' r='40'/></svg>")).toBe(
      false,
    );
    expect(needsChartRuntime("<script>new Chart(ctx, { type: 'bar' })</script>")).toBe(true);
    expect(needsChartRuntime("<script>new window.Chart(el, cfg)</script>")).toBe(true);
    expect(needsChartRuntime("<script>Chart.register(foo)</script>")).toBe(true);
    expect(needsChartRuntime("<script>Chart.defaults.color = '#fff'</script>")).toBe(true);
    expect(needsChartRuntime("<script>GoatViz.sparkline(el, [1,2,3])</script>")).toBe(true);
    expect(
      needsChartRuntime('<script src="https://cdn.jsdelivr.net/npm/chart.js"></script><canvas id="c"></canvas>'),
    ).toBe(true);
    expect(
      needsChartRuntime(
        '<script src="https://cdnjs.cloudflare.com/ajax/libs/Chart.js/4.4.1/chart.umd.min.js"></script>',
      ),
    ).toBe(true);
    expect(needsChartRuntime('<script src="https://unpkg.com/chart.js@4/dist/chart.umd.js"></script>')).toBe(
      true,
    );
  });

  it("strips external Chart.js CDN script tags while preserving inline scripts and markup", () => {
    const html = [
      '<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.1/dist/chart.umd.min.js"></script>',
      "<script src='https://cdnjs.cloudflare.com/ajax/libs/Chart.js/4.4.1/chart.umd.js'></script>",
      '<div class="card"><canvas id="c"></canvas></div>',
      "<script>new Chart(document.getElementById('c'), { type: 'bar', data: { labels: ['A'], datasets: [{ data: [1] }] } });</script>",
    ].join("\n");
    const rewritten = rewriteExternalChartScripts(html);
    expect(rewritten).not.toContain("cdn.jsdelivr.net");
    expect(rewritten).not.toContain("cdnjs.cloudflare.com");
    expect(rewritten).toContain('<canvas id="c"></canvas>');
    expect(rewritten).toContain("new Chart(");
  });

  it("executes in an isolated VM and exposes window.GoatViz (24 icons, sparkline, gauge, chart, colors) and window.Chart", () => {
    const winListeners = new Map<string, Array<(ev: unknown) => void>>();
    let canvasDrawCalls = 0;
    const drawn: Array<{ text: string; x: number }> = [];

    function makeFakeCtx() {
      return {
        setTransform: () => {},
        clearRect: () => {},
        fillRect: () => {
          canvasDrawCalls += 1;
        },
        fillText: (text: string, x: number) => { drawn.push({ text, x }); },
        measureText: (t: string) => ({ width: t.length * 6 }),
        beginPath: () => {},
        moveTo: () => {},
        lineTo: () => {},
        bezierCurveTo: () => {},
        arc: () => {},
        closePath: () => {},
        fill: () => {
          canvasDrawCalls += 1;
        },
        stroke: () => {
          canvasDrawCalls += 1;
        },
        setLineDash: () => {},
        fillStyle: "",
        strokeStyle: "",
        lineWidth: 1,
        font: "",
        textAlign: "left",
        textBaseline: "top",
        globalAlpha: 1,
      };
    }

    interface CanvasParent {
      clientWidth: number;
      clientHeight: number;
      style?: { height?: string };
      children?: unknown[];
      __computedPadding?: { top?: string; bottom?: string; left?: string; right?: string };
    }

    function makeFakeCanvas(width = 480, height = 240) {
      const listeners = new Map<string, Array<(ev: unknown) => void>>();
      const style: { width?: string; height?: string; display?: string } = {};
      const parentElement: CanvasParent = { clientWidth: 480, clientHeight: 240 };
      return {
        tagName: "CANVAS",
        isConnected: true,
        width,
        height,
        clientWidth: width,
        clientHeight: height,
        style,
        parentElement,
        getAttribute: (_name: string): string | null => null,
        getContext: () => makeFakeCtx(),
        getBoundingClientRect: () => ({ left: 0, top: 0, width: 480, height: 240 }),
        addEventListener: (t: string, fn: (ev: unknown) => void) => {
          const list = listeners.get(t) ?? [];
          list.push(fn);
          listeners.set(t, list);
        },
        removeEventListener: (t: string, fn: (ev: unknown) => void) => {
          const list = listeners.get(t);
          if (list) {
            const idx = list.indexOf(fn);
            if (idx >= 0) list.splice(idx, 1);
          }
        },
        toDataURL: () => "data:image/png;base64,abc",
      };
    }

    function makeFakeDiv() {
      const children: unknown[] = [];
      return {
        tagName: "DIV",
        isConnected: true,
        clientWidth: 160,
        innerHTML: "",
        style: {},
        querySelector: () => null,
        appendChild: (c: unknown) => {
          children.push(c);
          return c;
        },
        children,
      };
    }

    const bodyChildren: unknown[] = [];
    const docObj = {
      documentElement: {
        classList: { contains: (c: string) => c === "dark" },
        getAttribute: (k: string) => (k === "data-theme" ? "dark" : null),
      },
      body: {
        appendChild: (c: unknown) => {
          bodyChildren.push(c);
          return c;
        },
      },
      createElement: (tag: string) => (tag === "canvas" ? makeFakeCanvas() : makeFakeDiv()),
      getElementById: () => null,
      querySelector: () => null,
    };

    const resizeCallbacks: Array<() => void> = [];
    class FakeResizeObserver {
      private readonly cb: () => void;
      constructor(cb: () => void) {
        this.cb = cb;
      }
      observe() {
        resizeCallbacks.push(this.cb);
      }
      disconnect() {
        const idx = resizeCallbacks.indexOf(this.cb);
        if (idx >= 0) resizeCallbacks.splice(idx, 1);
      }
    }

    const winObj: Record<string, unknown> = {
      devicePixelRatio: 2,
      innerWidth: 640,
      getComputedStyle: (el?: Pick<CanvasParent, "__computedPadding">) => ({
        getPropertyValue: (k: string) => (k === "--chart-1" ? "#3b82f6" : ""),
        paddingTop: el?.__computedPadding?.top ?? "0px",
        paddingBottom: el?.__computedPadding?.bottom ?? "0px",
        paddingLeft: el?.__computedPadding?.left ?? "0px",
        paddingRight: el?.__computedPadding?.right ?? "0px",
      }),
      addEventListener: (t: string, fn: (ev: unknown) => void) => {
        const list = winListeners.get(t) ?? [];
        list.push(fn);
        winListeners.set(t, list);
      },
    };

    NodeVM.runInNewContext(GOAT_VIZ_CHART_RUNTIME_JS, {
      window: winObj,
      document: docObj,
      ResizeObserver: FakeResizeObserver,
    });

    const GoatViz = winObj.GoatViz as {
      colors: () => { dark: boolean; palette: string[] };
      icon: (name: string, size?: number) => string;
      sparkline: (el: unknown, vals: number[], opts?: Record<string, unknown>) => unknown;
      gauge: (el: unknown, val: number, opts?: Record<string, unknown>) => unknown;
      chart: (el: unknown, spec: Record<string, unknown>) => { destroy: () => void };
    };
    const ChartCtor = winObj.Chart as {
      new (target: unknown, cfg: Record<string, unknown>): {
        id: number;
        update: () => void;
        resize: () => void;
        destroy: () => void;
      };
      defaults: Record<string, unknown>;
      register: (...args: unknown[]) => void;
      getChart: (target: unknown) => unknown;
    };

    expect(GoatViz).toBeDefined();
    expect(ChartCtor).toBeDefined();

    function notifyResize() {
      for (const cb of [...resizeCallbacks]) cb();
    }

    const wide = makeFakeCanvas(300, 150);
    wide.parentElement = { clientWidth: 660, clientHeight: 220, style: { height: "220px" } };
    const wideChart = new ChartCtor(wide, {
      type: "bar",
      data: {
        labels: ["Engines & ACP (264f)", "Super Long Horizontal Bar Label That Exceeds Forty Two Percent Budget"],
        datasets: [{ data: [1, 2] }],
      },
      options: { indexAxis: "y" },
    });
    expect(wide.width).toBe(1320);
    expect(wide.height).toBe(440);
    expect(wide.style.width).toBe("100%");
    expect(wide.style.height).toBe("220px");
    expect(drawn.some((entry) => entry.text === "Engines & ACP (264f)")).toBe(true);
    expect(drawn.some((entry) => entry.text.endsWith("…") && entry.text.length > 15)).toBe(true);
    // ResizeObserver triggers clean width resize without growing height
    wide.parentElement.clientWidth = 400;
    notifyResize();
    expect(wide.width).toBe(800);
    expect(wide.height).toBe(440);
    wideChart.destroy();

    const sized = makeFakeCanvas();
    sized.clientWidth = 400;
    sized.clientHeight = 200;
    sized.getAttribute = (name) => name === "width" ? "400" : name === "height" ? "200" : null;
    const sizedChart = new ChartCtor(sized, { data: { labels: [], datasets: [] } });
    expect(sized.width).toBe(800);
    expect(sized.height).toBe(400);
    sizedChart.destroy();

    const inline = makeFakeCanvas();
    inline.style = { width: "380px", height: "180px" };
    inline.clientWidth = 380;
    inline.clientHeight = 180;
    const inlineChart = new ChartCtor(inline, { data: { labels: [], datasets: [] } });
    expect(inline.style.width).toBe("380px");
    expect(inline.style.height).toBe("180px");
    expect(inline.width).toBe(760);
    expect(inline.height).toBe(360);
    inlineChart.destroy();
    // Auto-height parent (both unset and explicit style.height="auto") with vertical padding stays idempotent
    const auto = makeFakeCanvas(300, 150);
    auto.parentElement = {
      clientWidth: 284,
      clientHeight: 174,
      style: { height: "auto" },
      __computedPadding: { top: "12px", bottom: "12px", left: "12px", right: "12px" },
    };
    const autoChart = new ChartCtor(auto, { data: { labels: [], datasets: [] } });
    expect(auto.style.height).toBe("240px");
    expect(auto.width).toBe(520);
    // Simulate browser growing padded auto-height parent to match canvas + 24px padding
    auto.clientHeight = 240;
    auto.parentElement.clientHeight = 264;
    notifyResize();
    notifyResize();
    expect(auto.style.height).toBe("240px");
    expect(auto.height).toBe(480);
    autoChart.destroy();

    function makeResponsiveCanvas() {
      const canvas = makeFakeCanvas();
      const style = canvas.style;
      Object.defineProperty(canvas, "clientHeight", {
        get: () => {
          const parsed = style.height ? Number.parseFloat(style.height) : Number.NaN;
          return Number.isFinite(parsed) ? parsed : 150;
        },
        configurable: true,
      });
      return canvas;
    }

    function checkStableHeight(canvas: ReturnType<typeof makeFakeCanvas>, css: string, pixels: number, cycles: number) {
      const style = canvas.style;
      const chart = new ChartCtor(canvas, { data: { labels: ["A"], datasets: [{ data: [1] }] } });
      expect(style.height).toBe(css);
      expect(canvas.height).toBe(pixels);
      for (let i = 0; i < cycles; i++) notifyResize();
      expect(style.height).toBe(css);
      expect(canvas.height).toBe(pixels);
      chart.destroy();
    }

    // Auto-height parent with a 30px in-flow sibling, with and without the children collection.
    for (const includeChildren of [true, false]) {
      const canvas = makeResponsiveCanvas();
      canvas.parentElement = {
        clientWidth: 600,
        get clientHeight() {
          return canvas.clientHeight + 30;
        },
        style: {},
        ...(includeChildren ? { children: [{ tagName: "H3" }, canvas] } : {}),
      };
      checkStableHeight(canvas, "240px", 480, 5);
    }

    // A percentage height resolving to auto must not grow with non-collapsing vertical margins.
    for (const marginPx of [30, 140]) {
      const canvas = makeResponsiveCanvas();
      canvas.parentElement = {
        clientWidth: 600,
        get clientHeight() {
          return canvas.clientHeight + marginPx;
        },
        style: { height: "100%" },
        children: [canvas],
      };
      checkStableHeight(canvas, "240px", 480, 5);
    }

    // Definite 220px parent, constrained by either percentage height or a CSS class.
    for (const style of [{ height: "100%" }, {}]) {
      const canvas = makeResponsiveCanvas();
      canvas.parentElement = { clientWidth: 600, clientHeight: 220, style, children: [canvas] };
      checkStableHeight(canvas, "220px", 440, 3);
    }

    // Dynamic HTML width/height attribute canvas without inline CSS at DPR=2 must NOT escalate 400->800->1600->3200
    {
      let attrW = 400;
      let attrH = 200;
      const dynAttr = makeFakeCanvas();
      const dynStyle = dynAttr.style;
      dynAttr.parentElement = { clientWidth: 660, clientHeight: 260, style: {} };
      dynAttr.getAttribute = (name: string) => (name === "width" ? String(attrW) : name === "height" ? String(attrH) : null);
      Object.defineProperties(dynAttr, {
        width: { get: () => attrW, set: (v: number) => { attrW = Number(v); }, configurable: true },
        height: { get: () => attrH, set: (v: number) => { attrH = Number(v); }, configurable: true },
        clientWidth: { get: () => (dynStyle.width ? Number.parseFloat(dynStyle.width) : attrW), configurable: true },
        clientHeight: { get: () => (dynStyle.height ? Number.parseFloat(dynStyle.height) : attrH), configurable: true },
      });
      function expectFrozenSize() {
        expect(dynStyle.width).toBe("400px");
        expect(dynStyle.height).toBe("200px");
        expect(dynAttr.width).toBe(800);
        expect(dynAttr.height).toBe(400);
      }
      const dynChart = new ChartCtor(dynAttr, { data: { labels: ["A"], datasets: [{ data: [1] }] } });
      expectFrozenSize();
      for (let i = 0; i < 4; i++) {
        dynChart.resize();
        dynChart.update();
        notifyResize();
      }
      expectFrozenSize();
      expect(dynAttr.clientWidth).toBe(400);
      expect(dynAttr.clientHeight).toBe(200);
      dynChart.destroy();
      // Destroy + recreate on same canvas keeps frozen CSS display dimensions & DPR backing size
      const dynChart2 = new ChartCtor(dynAttr, { data: { labels: ["A"], datasets: [{ data: [2] }] } });
      expectFrozenSize();
      dynChart2.destroy();
    }
    // Vertical bar and line x-axis last-label collision guard on narrow 300px chart
    const narrow = makeFakeCanvas(300, 150);
    narrow.parentElement = { clientWidth: 300, clientHeight: 220, style: { height: "220px" } };
    const ticks = Array.from({ length: 8 }, (_, i) => `12/0${i + 1}`);
    for (const chartType of ["bar", "line"] as const) {
      drawn.length = 0;
      const tickChart = new ChartCtor(narrow, { type: chartType, data: { labels: ticks, datasets: [{ data: ticks.map(() => 1) }] } });
      const positions = drawn.filter((entry) => ticks.includes(entry.text));
      expect(positions.length).toBeGreaterThanOrEqual(2);
      for (let i = 1; i < positions.length; i++) {
        expect(positions[i]!.x - positions[i - 1]!.x).toBeGreaterThanOrEqual(36);
      }
      tickChart.destroy();
    }
    expect(GoatViz.colors().palette[0]).toBe("#3b82f6");

    // 24 distinct crisp stroke SVG icons
    const iconNames = [
      "trending-up",
      "trending-down",
      "bar-chart",
      "line-chart",
      "pie-chart",
      "activity",
      "check",
      "check-circle",
      "x",
      "alert-triangle",
      "info",
      "arrow-up",
      "arrow-down",
      "arrow-right",
      "clock",
      "calendar",
      "cpu",
      "database",
      "globe",
      "layers",
      "zap",
      "users",
      "dollar",
      "target",
    ];
    expect(iconNames).toHaveLength(24);
    for (const name of iconNames) {
      const svg = GoatViz.icon(name, 20);
      expect(svg).toContain('width="20"');
      expect(svg).toContain('viewBox="0 0 24 24"');
    }

    // Sparkline & gauge render valid SVG
    const sparkEl = makeFakeDiv();
    GoatViz.sparkline(sparkEl, [10, 20, 15, 30]);
    expect(sparkEl.innerHTML).toContain("<svg");
    expect(sparkEl.innerHTML).toContain("<path");

    const gaugeEl = makeFakeDiv();
    GoatViz.gauge(gaugeEl, 76, { label: "CPU", unit: "%" });
    expect(gaugeEl.innerHTML).toContain("76%");
    expect(gaugeEl.innerHTML).toContain("CPU");

    // All Chart types render cleanly without throwing
    const chartTypes: Array<Record<string, unknown>> = [
      {
        type: "bar",
        data: { labels: ["A", "B"], datasets: [{ label: "S1", data: [10, 25] }] },
      },
      {
        type: "bar",
        data: {
          labels: ["A", "B"],
          datasets: [
            { label: "S1", data: [10, 20] },
            { label: "S2", data: [5, 15] },
          ],
        },
        options: { indexAxis: "y", scales: { x: { stacked: true } } },
      },
      {
        type: "line",
        data: {
          labels: ["1", "2", "3"],
          datasets: [{ label: "L", data: [5, 12, 9], fill: true, tension: 0.4, borderDash: [4, 2] }],
        },
      },
      { type: "pie", data: { labels: ["X", "Y"], datasets: [{ data: [60, 40] }] } },
      {
        type: "doughnut",
        data: { labels: ["X", "Y"], datasets: [{ data: [70, 30] }] },
        options: { cutout: "60%" },
      },
      {
        type: "scatter",
        data: { datasets: [{ label: "Pts", data: [{ x: 1, y: 2 }, { x: 4, y: 8 }] }] },
      },
      {
        type: "bubble",
        data: { datasets: [{ label: "B", data: [{ x: 2, y: 5, r: 8 }] }] },
      },
      {
        type: "radar",
        data: { labels: ["Speed", "Safety", "UX"], datasets: [{ label: "GOAT", data: [95, 98, 92] }] },
      },
      {
        type: "polarArea",
        data: { labels: ["A", "B", "C"], datasets: [{ data: [10, 20, 15] }] },
      },
    ];

    for (const cfg of chartTypes) {
      const cv = makeFakeCanvas();
      const chart = new ChartCtor(cv, cfg);
      expect(ChartCtor.getChart(cv)).toBe(chart);
      chart.update();
      chart.resize();
      chart.destroy();
      expect(ChartCtor.getChart(cv)).toBeUndefined();
    }
    expect(canvasDrawCalls).toBeGreaterThan(20);

    // themechange redraws live charts & prunes disconnected nodes
    const liveCanvas = makeFakeCanvas();
    const deadCanvas = makeFakeCanvas();
    const cLive = new ChartCtor(liveCanvas, chartTypes[0]!);
    const cDead = new ChartCtor(deadCanvas, chartTypes[0]!);
    deadCanvas.isConnected = false;
    const beforeDraws = canvasDrawCalls;
    for (const fn of winListeners.get("themechange") ?? []) fn({});
    expect(canvasDrawCalls).toBeGreaterThan(beforeDraws);
    expect(ChartCtor.getChart(liveCanvas)).toBe(cLive);
    expect(ChartCtor.getChart(deadCanvas)).toBeUndefined();
    cLive.destroy();
    cDead.destroy();
  });
});
