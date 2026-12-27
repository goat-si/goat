import { describe, expect, it } from "vitest";
import {
  CHART_JSON_MAX_BYTES,
  MAX_LABEL_CHARS,
  MAX_PIE_SLICES,
  MAX_POINTS,
  MAX_SERIES,
  MAX_TITLE_CHARS,
  MAX_TOTAL_PRIMITIVES,
  parseChartJson,
  tryRepairPartialJson,
} from "./chartJson.ts";
import { computeChartLayout, computeNiceTicks, formatChartValue } from "./chartLayout.ts";

// Zone B has no DOM or Node types, and every runtime these tests use has the clock.
const { performance } = globalThis as unknown as { readonly performance: { now(): number } };

describe("chartJson — parsing, normalization, security & streaming repair", () => {
  it("parses canonical bar, grouped-bar, stacked-bar, line, area, pie, donut, and scatter charts", () => {
    const bar = parseChartJson(
      JSON.stringify({
        type: "bar",
        title: "Quarterly Revenue",
        unit: "$",
        labels: ["Q1", "Q2", "Q3", "Q4"],
        values: [120, 180, 150, 240],
      }),
    );
    expect(bar.ok).toBe(true);
    if (!bar.ok) return;
    expect(bar.repaired).toBe(false);
    expect(bar.spec.type).toBe("bar");
    expect(bar.spec.orientation).toBe("vertical");
    expect(bar.spec.title).toBe("Quarterly Revenue");
    expect(bar.spec.series[0]?.values).toEqual([120, 180, 150, 240]);

    const donut = parseChartJson(
      JSON.stringify({
        type: "doughnut",
        labels: ["Web", "iOS", "Android"],
        values: [50, 30, 20],
      }),
    );
    expect(donut.ok).toBe(true);
    if (donut.ok) {
      expect(donut.spec.type).toBe("donut");
    }

    const hbar = parseChartJson(
      JSON.stringify({
        type: "horizontal-bar",
        labels: ["Rust", "TypeScript"],
        values: [92, 85],
      }),
    );
    expect(hbar.ok).toBe(true);
    if (hbar.ok) {
      expect(hbar.spec.type).toBe("bar");
      expect(hbar.spec.orientation).toBe("horizontal");
    }

    const scatter = parseChartJson(
      JSON.stringify({
        type: "scatter",
        series: [
          {
            name: "Latency vs Load",
            points: [
              { x: 10, y: 12, label: "Low" },
              [50, 34],
              { x: 100, y: 95, label: "Peak" },
            ],
          },
        ],
      }),
    );
    expect(scatter.ok).toBe(true);
    if (scatter.ok) {
      expect(scatter.spec.series[0]?.points?.length).toBe(3);
      expect(scatter.spec.series[0]?.points?.[1]).toEqual({ x: 50, y: 34 });
    }
  });

  it("supports forgiving charts_widget_v2 aliases (chartType, meta, data[], xKey, series.dataKey, layout:vertical)", () => {
    const res = parseChartJson(
      JSON.stringify({
        chartType: "bar",
        layout: "vertical",
        meta: {
          title: "Latency P95",
          description: "Milliseconds by endpoint",
          footer: "Source: telemetry",
        },
        xKey: "endpoint",
        xAxisLabel: "Endpoint",
        yAxisLabel: "Latency",
        series: [
          { dataKey: "p50", label: "P50", valueSuffix: "ms", color: "#2dd4bf" },
          { dataKey: "p95", label: "P95", valueSuffix: "ms", color: "#fb7185" },
        ],
        data: [
          { endpoint: "/chat", p50: 42, p95: 118 },
          { endpoint: "/search", p50: 19, p95: 65 },
        ],
      }),
    );
    expect(res.ok).toBe(true);
    if (!res.ok) return;
    expect(res.spec.type).toBe("bar");
    expect(res.spec.orientation).toBe("horizontal");
    expect(res.spec.title).toBe("Latency P95");
    expect(res.spec.subtitle).toBe("Milliseconds by endpoint");
    expect(res.spec.footer).toBe("Source: telemetry");
    expect(res.spec.xLabel).toBe("Endpoint");
    expect(res.spec.yLabel).toBe("Latency");
    expect(res.spec.labels).toEqual(["/chat", "/search"]);
    expect(res.spec.series).toHaveLength(2);
    expect(res.spec.series[0]?.values).toEqual([42, 19]);
    expect(res.spec.series[1]?.color).toBe("#fb7185");
  });

  it("blocks prototype pollution, unsafe color strings, and enforces byte/size/slice/char bounds", () => {
    const poisoned =
      '{"type":"bar","__proto__":{"polluted":true},"constructor":{"bad":1},"prototype":{"x":1},"labels":["A","B"],"series":[{"name":"S1","color":"url(https://evil.example)","values":[10,20]},{"name":"S2","color":"#10b981","values":[5,15]}]}';
    const res = parseChartJson(poisoned);
    expect(res.ok).toBe(true);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    if (!res.ok) return;
    expect(res.spec.series[0]?.color).toBeUndefined();
    expect(res.spec.series[1]?.color).toBe("#10b981");

    // 64 KiB byte cap
    const huge = `{"type":"bar","labels":["A"],"values":[1],"title":"${"x".repeat(CHART_JSON_MAX_BYTES)}"}`;
    expect(parseChartJson(huge).ok).toBe(false);

    // Series, points, primitives & string clamping
    const manySeries = Array.from({ length: MAX_SERIES + 5 }, (_, s) => ({
      name: `Series-${"n".repeat(MAX_LABEL_CHARS + 10)}-${s}`,
      values: Array.from({ length: MAX_POINTS + 50 }, (_, p) => p + 1),
    }));
    const clamped = parseChartJson(
      JSON.stringify({
        type: "line",
        title: "T".repeat(MAX_TITLE_CHARS + 40),
        labels: Array.from({ length: MAX_POINTS + 50 }, (_, i) => `L${i}`),
        series: manySeries,
      }),
    );
    expect(clamped.ok).toBe(true);
    if (clamped.ok) {
      expect(clamped.spec.title?.length).toBe(MAX_TITLE_CHARS);
      expect(clamped.spec.series.length).toBe(MAX_SERIES);
      expect(clamped.spec.series[0]?.name.length).toBe(MAX_LABEL_CHARS);
      expect(clamped.spec.series.length * (clamped.spec.series[0]?.values.length ?? 0)).toBeLessThanOrEqual(
        MAX_TOTAL_PRIMITIVES,
      );
    }

    // Pie slice cap (> 24 merges tail into "Other") & negative clamping
    const pieRes = parseChartJson(
      JSON.stringify({
        type: "pie",
        labels: Array.from({ length: MAX_PIE_SLICES + 6 }, (_, i) => `Item ${i}`),
        values: Array.from({ length: MAX_PIE_SLICES + 6 }, (_, i) => (i === 0 ? -5 : i + 1)),
      }),
    );
    expect(pieRes.ok).toBe(true);
    if (pieRes.ok) {
      expect(pieRes.spec.labels.length).toBe(MAX_PIE_SLICES);
      expect(pieRes.spec.labels[MAX_PIE_SLICES - 1]).toBe("Other");
      expect(pieRes.spec.series[0]?.values[0]).toBe(0);
    }
  });

  it("repairs streaming partial JSON in O(n) without throwing", () => {
    const partial1 = '{"type":"bar","title":"Sales","labels":["Jan","Feb"],"values":[120, 18';
    const repaired1 = tryRepairPartialJson(partial1);
    expect(repaired1).not.toBeNull();
    const parsed1 = parseChartJson(partial1, { streaming: true });
    expect(parsed1.ok).toBe(true);
    if (parsed1.ok) {
      expect(parsed1.repaired).toBe(true);
      expect(parsed1.spec.series[0]?.values).toEqual([120, 18]);
    }

    const partial2 = '{"type":"line","labels":["Mon","Tue"],"values":[10,20],"subti';
    const parsed2 = parseChartJson(partial2, { streaming: true });
    expect(parsed2.ok).toBe(true);
    if (parsed2.ok) {
      expect(parsed2.repaired).toBe(true);
      expect(parsed2.spec.labels).toEqual(["Mon", "Tue"]);
    }

    // Non-streaming rejects partial JSON cleanly
    expect(parseChartJson(partial1, { streaming: false }).ok).toBe(false);
  });

  it("computes deterministic SVG geometry, 1-2-5 nice ticks, and formatted values", () => {
    const ticks = computeNiceTicks(0, 93, 5);
    expect(ticks.min).toBe(0);
    expect(ticks.max).toBeGreaterThanOrEqual(93);
    expect(ticks.values.length).toBeGreaterThanOrEqual(2);

    expect(formatChartValue(1500, "$")).toBe("$1,500");
    expect(formatChartValue(2_500_000, "$")).toBe("$2.5M");
    expect(formatChartValue(42.5, "%")).toBe("42.5%");

    const parsed = parseChartJson(
      JSON.stringify({
        type: "stacked-bar",
        title: "Stacked",
        labels: ["A", "B", "C"],
        series: [
          { name: "Alpha", values: [10, 20, 30] },
          { name: "Beta", values: [5, 15, 25] },
        ],
      }),
    );
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;

    const layout = computeChartLayout(parsed.spec, 520);
    expect(layout.width).toBe(520);
    expect(layout.height).toBe(260);
    expect(layout.viewBox).toBe("0 0 520 260");
    expect(layout.bars).toHaveLength(6);
    expect(layout.hitTargets).toHaveLength(3);
    expect(layout.legend).toHaveLength(2);

    // Hiding series 1 recomputes bars cleanly
    const hiddenLayout = computeChartLayout(parsed.spec, 520, { hiddenSeries: new Set([1]) });
    expect(hiddenLayout.bars).toHaveLength(3);

    // Area chart produces both strokePath and areaPath, respecting null gaps
    const areaParsed = parseChartJson(
      JSON.stringify({
        type: "area",
        labels: ["1", "2", "3", "4"],
        values: [10, null, 25, 40],
      }),
    );
    expect(areaParsed.ok).toBe(true);
    if (areaParsed.ok) {
      const areaLayout = computeChartLayout(areaParsed.spec, 480);
      expect(areaLayout.lines).toHaveLength(1);
      expect(areaLayout.lines[0]?.strokePath).toContain("M");
      expect(areaLayout.lines[0]?.areaPath).toContain("Z");
      expect(areaLayout.lines[0]?.points).toHaveLength(3);
    }

    // Donut chart computes slices + center total
    const donutParsed = parseChartJson(
      JSON.stringify({
        type: "donut",
        labels: ["Desktop", "Mobile"],
        values: [65, 35],
        unit: "%",
      }),
    );
    expect(donutParsed.ok).toBe(true);
    if (donutParsed.ok) {
      const donutLayout = computeChartLayout(donutParsed.spec, 400);
      expect(donutLayout.slices).toHaveLength(2);
      expect(donutLayout.donutCenter?.total).toBe(100);
      expect(donutLayout.donutCenter?.formattedTotal).toBe("100%");
    }
  });

  it("repairs 30+ KiB escaped-quote partial JSON in linear time (< 50ms) and rejects 5/7-digit hex colors", () => {
    const escapedQuotes = '\\"'.repeat(16_000); // 32 KiB of escaped quotes inside a partial string
    const partialPayload = `{"type":"bar","labels":["A","B"],"values":[10,20],"title":"${escapedQuotes}`;
    expect(partialPayload.length).toBeGreaterThan(30_000);

    const startMs = performance.now();
    const repaired = tryRepairPartialJson(partialPayload);
    const parsed = parseChartJson(partialPayload, { streaming: true });
    const elapsedMs = performance.now() - startMs;

    expect(repaired?.endsWith("}")).toBe(true);
    expect(parsed.ok).toBe(true);
    expect(elapsedMs).toBeLessThan(50);

    // Dangling key with escaped quotes & colon also strips linearly
    const partialKeyColon = `{"type":"bar","labels":["A"],"values":[1],"${escapedQuotes}":`;
    const keyStartMs = performance.now();
    const parsedKeyColon = parseChartJson(partialKeyColon, { streaming: true });
    expect(performance.now() - keyStartMs).toBeLessThan(50);
    expect(parsedKeyColon.ok).toBe(true);

    // Invalid 5-digit and 7-digit hex colors are dropped (not passed through as CSS colors)
    const hexParsed = parseChartJson(
      JSON.stringify({
        type: "bar",
        labels: ["A", "B", "C", "D"],
        series: [
          { name: "Valid3", values: [1, 2, 3, 4], color: "#abc" },
          { name: "Valid4", values: [1, 2, 3, 4], color: "#abcd" },
          { name: "Valid6", values: [1, 2, 3, 4], color: "#aabbcc" },
          { name: "Valid8", values: [1, 2, 3, 4], color: "#aabbccdd" },
          { name: "Invalid5", values: [1, 2, 3, 4], color: "#12345" },
          { name: "Invalid7", values: [1, 2, 3, 4], color: "#1234567" },
        ],
      }),
    );
    expect(hexParsed.ok).toBe(true);
    if (hexParsed.ok) {
      expect(hexParsed.spec.series[0]?.color).toBe("#abc");
      expect(hexParsed.spec.series[1]?.color).toBe("#abcd");
      expect(hexParsed.spec.series[2]?.color).toBe("#aabbcc");
      expect(hexParsed.spec.series[3]?.color).toBe("#aabbccdd");
      expect(hexParsed.spec.series[4]?.color).toBeUndefined();
      expect(hexParsed.spec.series[5]?.color).toBeUndefined();
    }
  });
});
