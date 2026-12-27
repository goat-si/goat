// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { goatVizBootstrapHtml } from "@goat2/client/runtime/shared/htmlRender";
import { GOAT_VIZ_CSP } from "@goat2/client/html-render";
import { GOAT_VIZ_CHART_RUNTIME_JS } from "@goat2/client/viz-chart-runtime";
import ChatMarkdown from "../../ChatMarkdown.tsx";
import { ChartJsonCard } from "../ChartJsonCard.tsx";
import { LiveVisualFrame } from "../LiveVisualFrame.tsx";
import { __resetWidgetViewportLruForTests } from "../../../timeline/widgetViewportLru.ts";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "@goat2/client/theme-palettes";

const DEFAULT_PALETTES = { dark: GOAT_DARK_THEME_COLORS, light: GOAT_LIGHT_THEME_COLORS };
const GOAT_VIZ_BOOTSTRAP_HTML = goatVizBootstrapHtml(DEFAULT_PALETTES);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeAll(() => ChatMarkdown.preloadVisuals(), 30_000);

const ENV_ID = EnvironmentId.make("goat2-local");
let cleanup: (() => void) | null = null;

function readWorkspaceFile(relativeFromHere: string): string {
  return readFileSync(fileURLToPath(new URL(relativeFromHere, import.meta.url)), "utf8");
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  __resetWidgetViewportLruForTests();
  vi.useRealTimers();
});

describe("Visualize P1 — Static Security & Perf Invariants", () => {
  const newSources: ReadonlyArray<readonly [string, string]> = [
    ["ChartJsonCard.tsx", "../ChartJsonCard.tsx"],
    ["vizChartRuntimeLazy.ts", "../../../lib/liveVisual/vizChartRuntimeLazy.ts"],
    ["LiveVisualFrame.tsx", "../LiveVisualFrame.tsx"],
  ];

  it("enforces zero allow-same-origin, zero unsafe-eval, zero https: CSP, and zero banned APIs/CSS", () => {
    expect(GOAT_VIZ_CSP).not.toContain("allow-same-origin");
    expect(GOAT_VIZ_CSP).not.toContain("unsafe-eval");
    expect(GOAT_VIZ_CSP).not.toContain("https:");

    for (const [label, relPath] of newSources) {
      const src = readWorkspaceFile(relPath);
      const codeOnly = src
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/\/\/[^\n]*/g, "");
      expect(codeOnly, `${label}: no allow-same-origin`).not.toContain("allow-same-origin");
      expect(codeOnly, `${label}: no unsafe-eval`).not.toContain("unsafe-eval");
      expect(codeOnly, `${label}: no eval()`).not.toMatch(/\beval\s*\(/);
      expect(codeOnly, `${label}: no new Function`).not.toMatch(/\bnew\s+Function\b/);
      expect(codeOnly, `${label}: no MutationObserver`).not.toContain("MutationObserver");
      expect(codeOnly, `${label}: no backdrop-filter`).not.toContain("backdrop-filter");
      expect(codeOnly, `${label}: no backdrop-blur`).not.toContain("backdrop-blur");
      expect(codeOnly, `${label}: no will-change`).not.toContain("will-change");
      expect(codeOnly, `${label}: no :has()`).not.toContain(":has(");
    }

    const chartCardSrc = readWorkspaceFile("../ChartJsonCard.tsx");
    expect(chartCardSrc).toContain("layout style");
  });
});

describe("Visualize P1 — Native chart-json fast-path (0 iframes)", () => {
  it("renders bar, line, pie, and scatter charts via ChatMarkdown with 0 iframes", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const specs = [
      { type: "bar", title: "Bar Sales", labels: ["Q1", "Q2"], values: [100, 160] },
      { type: "line", title: "Line Latency", labels: ["1s", "2s", "3s"], values: [22, 18, 25] },
      { type: "pie", title: "Pie Share", labels: ["Web", "Mobile"], values: [65, 35] },
      {
        type: "scatter",
        title: "Scatter Points",
        series: [{ name: "Ops", points: [{ x: 1, y: 4 }, { x: 3, y: 9 }] }],
      },
    ];

    const markdown = specs
      .map((s) => ["```chart-json", JSON.stringify(s), "```"].join("\n"))
      .join("\n\n");

    await act(async () => {
      root.render(
        createElement(ChatMarkdown, {
          text: markdown,
          cwd: undefined,
          environmentId: ENV_ID,
          isStreaming: false,
        }),
      );
    });

    expect(host.querySelectorAll("iframe")).toHaveLength(0);
    const cards = host.querySelectorAll<HTMLElement>('[data-chart-json="true"]');
    expect(cards).toHaveLength(4);
    expect(cards[0]?.getAttribute("data-chart-type")).toBe("bar");
    expect(cards[0]?.querySelectorAll("svg rect").length).toBeGreaterThanOrEqual(2);
    expect(cards[1]?.getAttribute("data-chart-type")).toBe("line");
    expect(cards[1]?.querySelectorAll("svg path").length).toBeGreaterThanOrEqual(1);
    expect(cards[2]?.getAttribute("data-chart-type")).toBe("pie");
    expect(cards[2]?.querySelectorAll("svg path").length).toBeGreaterThanOrEqual(2);
    expect(cards[3]?.getAttribute("data-chart-type")).toBe("scatter");
    expect(cards[3]?.querySelectorAll("svg circle").length).toBeGreaterThanOrEqual(2);
  });

  it("holds last valid chart during streaming partial-JSON breaks without flicker, and falls back on invalid final JSON", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const fallbackNode = createElement("pre", { "data-testid": "code-fallback" }, "raw code");

    // 1. Streaming before first valid frame -> fixed 240px skeleton
    await act(async () => {
      root.render(
        createElement(ChartJsonCard, {
          code: '{"type":"bar',
          isFinal: false,
          fallback: fallbackNode,
        }),
      );
    });
    const skeleton = host.querySelector<HTMLElement>('[data-chart-skeleton="true"]');
    expect(skeleton).not.toBeNull();
    expect(skeleton?.style.height).toBe("240px");

    // 2. Valid partial streaming frame -> SVG renders immediately
    await act(async () => {
      root.render(
        createElement(ChartJsonCard, {
          code: '{"type":"bar","title":"Streaming Bar","labels":["A","B"],"values":[10, 2',
          isFinal: false,
          fallback: fallbackNode,
        }),
      );
    });
    expect(host.querySelector("svg")).not.toBeNull();
    expect(host.textContent).toContain("Streaming Bar");

    // 3. Mid-token broken frame -> holds last valid SVG chart with zero flicker
    await act(async () => {
      root.render(
        createElement(ChartJsonCard, {
          code: "not even json yet {{{",
          isFinal: false,
          fallback: fallbackNode,
        }),
      );
    });
    expect(host.querySelector("svg")).not.toBeNull();
    expect(host.textContent).toContain("Streaming Bar");

    // 4. Invalid final JSON -> silent fallback to code block
    await act(async () => {
      root.render(
        createElement(ChartJsonCard, {
          code: '{"type":"unknown","values":[]}',
          isFinal: true,
          fallback: fallbackNode,
        }),
      );
    });
    expect(host.querySelector("svg")).toBeNull();
    expect(host.querySelector('[data-testid="code-fallback"]')).not.toBeNull();
  });

  it("supports interactive hover readout and clickable legend series toggle", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const code = JSON.stringify({
      type: "grouped-bar",
      title: "Comparison",
      labels: ["Jan", "Feb"],
      series: [
        { name: "Actual", values: [100, 200] },
        { name: "Budget", values: [90, 180] },
      ],
    });

    await act(async () => {
      root.render(createElement(ChartJsonCard, { code, isFinal: true }));
    });

    const hitRects = host.querySelectorAll<SVGRectElement>('svg rect[fill="transparent"]');
    expect(hitRects.length).toBe(2);
    await act(async () => {
      hitRects[1]?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(host.querySelector('[data-chart-readout="true"]')?.textContent).toContain("Feb");
    expect(host.querySelector('[data-chart-readout="true"]')?.textContent).toContain("200");

    const legendBtn = host.querySelector<HTMLButtonElement>('[data-chart-legend-item="1"]');
    expect(legendBtn).not.toBeNull();
    expect(legendBtn?.getAttribute("aria-pressed")).toBe("true");
    await act(async () => {
      legendBtn?.click();
    });
    expect(legendBtn?.getAttribute("aria-pressed")).toBe("false");
  });
});

describe("Visualize P1 — Lazy offline chart runtime in LiveVisualFrame & bootstrap", () => {
  it("sends undefined runtimeJs for non-chart live-html, and strips CDN script + injects runtimeJs for chart live-html", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const postedToFrame: Array<Record<string, unknown>> = [];
    const originalMessageChannel = globalThis.MessageChannel;
    class FakeMessageChannel {
      port1 = {
        postMessage: (msg: Record<string, unknown>) => postedToFrame.push(msg),
        addEventListener: () => {},
        removeEventListener: () => {},
        start: () => {},
        close: () => {},
      };
      port2 = {};
    }
    vi.stubGlobal("MessageChannel", FakeMessageChannel);

    try {
      // 1. Non-chart live-html: 0 bytes of runtimeJs
      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            key: "viz-plain-1",
            id: "viz-plain-1",
            html: '<div class="card"><h3>KPI</h3><p>99.9%</p></div>',
            isFinal: true,
          }),
        );
      });
      await act(async () => {
        host.querySelector("iframe")?.dispatchEvent(new Event("load"));
        await Promise.resolve();
      });

      const plainPatches = postedToFrame.filter((m) => m.type === "goat/patch");
      expect(plainPatches.length).toBeGreaterThanOrEqual(1);
      for (const patch of plainPatches) {
        expect(patch.runtimeJs).toBeUndefined();
      }

      // 2. Chart live-html with external CDN script tag: strips CDN <script src> and lazily injects runtimeJs
      postedToFrame.length = 0;
      const chartHtml = [
        '<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.1/dist/chart.umd.min.js"></script>',
        '<canvas id="rev"></canvas>',
        "<script>new Chart(document.getElementById('rev'), { type: 'bar', data: { labels: ['A'], datasets: [{ data: [10] }] } });</script>",
      ].join("\n");

      await act(async () => {
        root.render(
          createElement(LiveVisualFrame, {
            key: "viz-chart-1",
            id: "viz-chart-1",
            html: chartHtml,
            isFinal: true,
          }),
        );
      });
      await act(async () => {
        host.querySelector("iframe")?.dispatchEvent(new Event("load"));
      });
      await vi.waitFor(() => {
        const patches = postedToFrame.filter((m) => m.type === "goat/patch");
        expect(patches.length).toBeGreaterThanOrEqual(1);
      });

      const chartPatches = postedToFrame.filter((m) => m.type === "goat/patch");
      const finalPatch = chartPatches.at(-1);
      expect(finalPatch?.isFinal).toBe(true);
      expect(String(finalPatch?.html ?? "")).not.toContain("cdn.jsdelivr.net");
      expect(String(finalPatch?.html ?? "")).toContain("new Chart(");
      expect(finalPatch?.runtimeJs).toBe(GOAT_VIZ_CHART_RUNTIME_JS);
    } finally {
      vi.stubGlobal("MessageChannel", originalMessageChannel);
    }
  });

  it("executes runtimeJs once via <script> injection before user scripts in bootstrap applyPatch", () => {
    const style = document.createElement("style");
    style.id = "goat-theme";
    document.head.appendChild(style);
    const rootEl = document.createElement("div");
    rootEl.id = "goat-viz-root";
    document.body.appendChild(rootEl);

    const scriptMatch = /<script>([\s\S]*?)<\/script>/.exec(GOAT_VIZ_BOOTSTRAP_HTML);
    expect(scriptMatch?.[1]).toBeDefined();
    // Bootstrap must NOT use eval or new Function for runtimeJs injection
    expect(scriptMatch![1]).not.toMatch(/\beval\s*\(/);
    expect(scriptMatch![1]).not.toMatch(/\bnew\s+Function\b/);

    // Run bootstrap inside jsdom window
    const runner = new Function(scriptMatch![1]!);
    runner();

    const patchFn = (window as unknown as Record<string, unknown>).__goatVizPatch as (p: {
      html: string;
      isFinal: boolean;
      seq: number;
      runtimeJs?: string;
    }) => void;
    expect(typeof patchFn).toBe("function");

    const winRec = window as unknown as Record<string, unknown>;
    delete winRec.__goatChartRuntimeLoaded;

    try {
      patchFn({
        seq: 1,
        isFinal: true,
        runtimeJs: "window.__testOrder = (window.__testOrder || []).concat(['runtime']);",
        html: "<div>ok</div><script>window.__testOrder = (window.__testOrder || []).concat(['user']);</script>",
      });

      expect(winRec.__goatChartRuntimeLoaded).toBe(true);
      const runtimeScript = document.getElementById("goat-viz-chart-runtime");
      expect(runtimeScript).not.toBeNull();
      expect(runtimeScript?.tagName).toBe("SCRIPT");
      expect(runtimeScript?.textContent).toContain("runtime");

      const userScripts = rootEl.querySelectorAll("script");
      expect(userScripts).toHaveLength(1);
      expect(userScripts[0]?.textContent).toContain("user");

      // Runtime script lives in <head>, strictly preceding user <script> in #goat-viz-root
      expect(
        Boolean(
          runtimeScript &&
            userScripts[0] &&
            (runtimeScript.compareDocumentPosition(userScripts[0]) &
              Node.DOCUMENT_POSITION_FOLLOWING),
        ),
      ).toBe(true);
    } finally {
      document.getElementById("goat-viz-chart-runtime")?.remove();
      style.remove();
    }
  });
});
