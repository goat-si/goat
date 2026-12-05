import * as NodeVM from "node:vm";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT_VIZ_CHART_RUNTIME_JS,
  GOAT_VIZ_CHART_RUNTIME_MAX_BYTES,
  needsChartRuntime,
  rewriteExternalChartScripts,
} from "./vizChartRuntime.ts";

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

    function makeFakeCtx() {
      return {
        setTransform: () => {},
        clearRect: () => {},
        fillRect: () => {
          canvasDrawCalls += 1;
        },
        fillText: () => {},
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

    function makeFakeCanvas() {
      const listeners = new Map<string, Array<(ev: unknown) => void>>();
      const el: Record<string, unknown> = {
        tagName: "CANVAS",
        isConnected: true,
        width: 480,
        height: 240,
        clientWidth: 480,
        clientHeight: 240,
        style: {},
        parentElement: { clientWidth: 480, clientHeight: 240 },
        getAttribute: () => null,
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
      return el;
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

    const winObj: Record<string, unknown> = {
      devicePixelRatio: 2,
      innerWidth: 640,
      getComputedStyle: () => ({
        getPropertyValue: (k: string) => (k === "--chart-1" ? "#3b82f6" : ""),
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
