// Places a parsed chart spec (chartJson.ts) on its canvas: scales, ticks, bars, lines, slices and hit targets.
import { CHART_COLOR_TOKENS, type NormalizedChartSpec } from "./chartJson.ts";
import type {
  ChartTick,
  ChartBarPrimitive,
  ChartLinePointPrimitive,
  ChartLinePrimitive,
  ChartSlicePrimitive,
  ChartScatterPointPrimitive,
  ChartLegendEntry,
  ChartHitReadoutItem,
  ChartHitTarget,
  ChartGridLine,
  ChartLayoutModel,
  ChartLayoutOptions,
} from "./chartLayoutModel.ts";
import { entryAt } from "./entryAt.ts";

export function formatChartValue(
  value: number,
  unit?: string,
  prefix?: string,
  suffix?: string,
): string {
  if (!Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  let numStr: string;
  if (abs >= 1_000_000_000) {
    numStr = `${+(value / 1_000_000_000).toFixed(2)}B`;
  } else if (abs >= 1_000_000) {
    numStr = `${+(value / 1_000_000).toFixed(2)}M`;
  } else if (abs >= 10_000) {
    numStr = `${+(value / 1_000).toFixed(1)}K`;
  } else if (Number.isInteger(value)) {
    numStr = value.toLocaleString("en-US");
  } else if (abs >= 100) {
    numStr = value.toFixed(1);
  } else if (abs >= 1) {
    numStr = String(+value.toFixed(2));
  } else {
    numStr = String(+value.toFixed(3));
  }

  const p = prefix ?? "";
  const s = suffix ?? "";
  if (p || s) {
    return `${p}${numStr}${s}`;
  }
  if (!unit) return numStr;
  if (unit === "%" || unit === "°" || unit === "°C" || unit === "°F") {
    return `${numStr}${unit}`;
  }
  if (unit === "$" || unit === "€" || unit === "£" || unit === "¥" || unit === "₩") {
    return value < 0 ? `-${unit}${numStr.replace(/^-/, "")}` : `${unit}${numStr}`;
  }
  return `${numStr} ${unit}`;
}

/**
 * Generates nice 1-2-5 scale ticks spanning `[minVal, maxVal]`.
 */
export function computeNiceTicks(
  minVal: number,
  maxVal: number,
  targetCount = 5,
): { readonly min: number; readonly max: number; readonly step: number; readonly values: ReadonlyArray<number> } {
  let lo = Number.isFinite(minVal) ? minVal : 0;
  let hi = Number.isFinite(maxVal) ? maxVal : 1;
  if (lo > hi) {
    const tmp = lo;
    lo = hi;
    hi = tmp;
  }
  if (lo === hi) {
    if (lo === 0) {
      hi = 1;
    } else if (lo > 0) {
      lo = 0;
      hi = hi * 1.2;
    } else {
      hi = 0;
      lo = lo * 1.2;
    }
  }
  const range = hi - lo;
  const rawStep = range / Math.max(2, targetCount - 1);
  const exp = Math.floor(Math.log10(rawStep));
  const mag = Math.pow(10, exp);
  const frac = rawStep / mag;
  const niceFrac = frac <= 1 ? 1 : frac <= 2 ? 2 : frac <= 5 ? 5 : 10;
  const step = niceFrac * mag;
  const niceMin = Math.floor(lo / step) * step;
  const niceMax = Math.ceil(hi / step) * step;

  const values: number[] = [];
  const count = Math.min(12, Math.max(2, Math.round((niceMax - niceMin) / step) + 1));
  for (let i = 0; i < count; i++) {
    const v = niceMin + i * step;
    values.push(Math.abs(v) < step * 1e-9 ? 0 : +v.toPrecision(10));
  }
  return {
    min: values[0] ?? niceMin,
    max: values[values.length - 1] ?? niceMax,
    step,
    values,
  };
}

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

function truncateAxisLabel(label: string, maxChars: number): string {
  return label.length > maxChars ? `${label.slice(0, Math.max(1, maxChars - 1))}…` : label;
}

function arcPath(
  cx: number,
  cy: number,
  outerR: number,
  innerR: number,
  startAngle: number,
  endAngle: number,
): string {
  const sweep = endAngle - startAngle;
  // Full circle guard
  if (sweep >= Math.PI * 2 - 1e-4) {
    const mid = startAngle + Math.PI;
    return [
      arcPath(cx, cy, outerR, innerR, startAngle, mid),
      arcPath(cx, cy, outerR, innerR, mid, startAngle + Math.PI * 2 - 1e-5),
    ].join(" ");
  }
  const largeArc = sweep > Math.PI ? 1 : 0;
  const x1 = round2(cx + outerR * Math.cos(startAngle));
  const y1 = round2(cy + outerR * Math.sin(startAngle));
  const x2 = round2(cx + outerR * Math.cos(endAngle));
  const y2 = round2(cy + outerR * Math.sin(endAngle));

  if (innerR <= 0.5) {
    return `M${round2(cx)} ${round2(cy)} L${x1} ${y1} A${round2(outerR)} ${round2(outerR)} 0 ${largeArc} 1 ${x2} ${y2} Z`;
  }
  const ix1 = round2(cx + innerR * Math.cos(endAngle));
  const iy1 = round2(cy + innerR * Math.sin(endAngle));
  const ix2 = round2(cx + innerR * Math.cos(startAngle));
  const iy2 = round2(cy + innerR * Math.sin(startAngle));
  return `M${x1} ${y1} A${round2(outerR)} ${round2(outerR)} 0 ${largeArc} 1 ${x2} ${y2} L${ix1} ${iy1} A${round2(innerR)} ${round2(innerR)} 0 ${largeArc} 0 ${ix2} ${iy2} Z`;
}

export function computeChartHeight(spec: NormalizedChartSpec): number {
  if (
    (spec.type === "bar" || spec.type === "grouped-bar" || spec.type === "stacked-bar") &&
    spec.orientation === "horizontal"
  ) {
    const rows = Math.max(1, spec.labels.length);
    const perRow = spec.type === "grouped-bar" ? Math.max(30, spec.series.length * 14 + 12) : 34;
    return Math.min(420, Math.max(200, 48 + rows * perRow));
  }
  if (spec.title && spec.showLegend) return 260;
  return 240;
}

export function computeChartLayout(
  spec: NormalizedChartSpec,
  rawWidth: number,
  heightOrOpts?: number | ChartLayoutOptions,
): ChartLayoutModel {
  const width = Math.max(240, Math.min(1600, Number.isFinite(rawWidth) ? Math.round(rawWidth) : 560));
  const opts: ChartLayoutOptions =
    typeof heightOrOpts === "number" ? { height: heightOrOpts } : (heightOrOpts ?? {});
  const defaultHeight = computeChartHeight(spec);
  const height =
    typeof opts.height === "number" && Number.isFinite(opts.height)
      ? Math.max(140, Math.min(520, Math.round(opts.height)))
      : defaultHeight;
  const hidden = opts.hiddenSeries;

  const isPieLike = spec.type === "pie" || spec.type === "donut";
  const legend: ChartLegendEntry[] = isPieLike
    ? spec.labels.map((label, idx) => ({
        index: idx,
        name: label,
        colorIndex: idx % CHART_COLOR_TOKENS.length,
      }))
    : spec.series.map((s, idx) => ({
        index: idx,
        name: s.name,
        ...(s.color ? { color: s.color } : {}),
        colorIndex: s.colorIndex,
      }));

  const activeSeriesIndices = spec.series
    .map((_, idx) => idx)
    .filter((idx) => !hidden?.has(idx));

  if (isPieLike) {
    const firstSeries = spec.series[0];
    const slices: ChartSlicePrimitive[] = [];
    const hitTargets: ChartHitTarget[] = [];
    const pad = 16;
    const plotW = width - pad * 2;
    const plotH = height - pad * 2;
    const cx = round2(width / 2);
    const cy = round2(height / 2);
    const outerR = round2(Math.max(32, Math.min(plotW, plotH) * 0.44));
    const innerR = spec.type === "donut" ? round2(outerR * 0.56) : 0;

    const visibleItems: Array<{ index: number; label: string; value: number }> = [];
    if (firstSeries) {
      for (let i = 0; i < firstSeries.values.length; i++) {
        if (hidden?.has(i)) continue;
        const val = firstSeries.values[i] ?? 0;
        if (val > 0) {
          visibleItems.push({ index: i, label: spec.labels[i] ?? `#${i + 1}`, value: val });
        }
      }
    }
    const total = visibleItems.reduce((acc, item) => acc + item.value, 0);
    let angle = -Math.PI / 2;
    for (const item of visibleItems) {
      const frac = total > 0 ? item.value / total : 0;
      const nextAngle = angle + frac * Math.PI * 2;
      const mid = (angle + nextAngle) / 2;
      const labelR = innerR > 0 ? (innerR + outerR) / 2 : outerR * 0.62;
      const centroidX = round2(cx + labelR * Math.cos(mid));
      const centroidY = round2(cy + labelR * Math.sin(mid));
      const formattedValue = formatChartValue(
        item.value,
        spec.unit,
        firstSeries?.valuePrefix,
        firstSeries?.valueSuffix,
      );
      const pct = Math.round(frac * 1000) / 10;
      const colorIndex = item.index % CHART_COLOR_TOKENS.length;
      slices.push({
        index: item.index,
        label: item.label,
        value: item.value,
        percentage: pct,
        formattedValue,
        path: arcPath(cx, cy, outerR, innerR, angle, nextAngle),
        colorIndex,
        centroidX,
        centroidY,
        startAngle: angle,
        endAngle: nextAngle,
        innerRadius: innerR,
        outerRadius: outerR,
      });
      hitTargets.push({
        id: `slice-${item.index}`,
        x: round2(centroidX - 22),
        y: round2(centroidY - 22),
        width: 44,
        height: 44,
        focusX: centroidX,
        focusY: centroidY,
        seriesIndex: 0,
        pointIndex: item.index,
        title: item.label,
        items: [
          {
            name: item.label,
            value: `${formattedValue} (${pct}%)`,
            colorIndex,
          },
        ],
      });
      angle = nextAngle;
    }

    return {
      type: spec.type,
      orientation: "vertical",
      width,
      height,
      viewBox: `0 0 ${width} ${height}`,
      plotArea: { x: pad, y: pad, width: plotW, height: plotH },
      xTicks: [],
      yTicks: [],
      gridLines: [],
      bars: [],
      lines: [],
      slices,
      scatterPoints: [],
      legend,
      hitTargets,
      ...(spec.type === "donut"
        ? {
            donutCenter: {
              x: cx,
              y: cy,
              total,
              formattedTotal: formatChartValue(
                total,
                spec.unit,
                firstSeries?.valuePrefix,
                firstSeries?.valueSuffix,
              ),
            },
          }
        : {}),
    };
  }

  // Horizontal Bar / Grouped / Stacked Bar
  if (
    (spec.type === "bar" || spec.type === "grouped-bar" || spec.type === "stacked-bar") &&
    spec.orientation === "horizontal"
  ) {
    const maxLabelLen = Math.min(18, Math.max(6, ...spec.labels.map((l) => l.length)));
    const padLeft = Math.min(140, Math.max(64, maxLabelLen * 7 + 16));
    const padRight = spec.showValues ? 52 : 20;
    const padTop = 14;
    const padBottom = 32;
    const plotX = padLeft;
    const plotY = padTop;
    const plotW = Math.max(80, width - padLeft - padRight);
    const plotH = Math.max(60, height - padTop - padBottom);

    let minVal = 0;
    let maxVal = 0;
    if (spec.type === "stacked-bar") {
      for (let i = 0; i < spec.labels.length; i++) {
        let posSum = 0;
        let negSum = 0;
        for (const sIdx of activeSeriesIndices) {
          const v = spec.series[sIdx]?.values[i] ?? null;
          if (v !== null) {
            if (v >= 0) posSum += v;
            else negSum += v;
          }
        }
        if (posSum > maxVal) maxVal = posSum;
        if (negSum < minVal) minVal = negSum;
      }
    } else {
      for (const sIdx of activeSeriesIndices) {
        for (const v of spec.series[sIdx]?.values ?? []) {
          if (v !== null) {
            if (v > maxVal) maxVal = v;
            if (v < minVal) minVal = v;
          }
        }
      }
    }

    const scale = computeNiceTicks(minVal, maxVal, 5);
    const span = scale.max - scale.min || 1;
    const xOf = (v: number) => round2(plotX + ((v - scale.min) / span) * plotW);
    const zeroX = xOf(0);

    const xTicks: ChartTick[] = scale.values.map((v) => ({
      value: v,
      pos: xOf(v),
      label: formatChartValue(v, spec.unit),
    }));
    const gridLines: ChartGridLine[] = xTicks.map((t) => ({
      x1: t.pos,
      y1: plotY,
      x2: t.pos,
      y2: round2(plotY + plotH),
    }));

    const rows = Math.max(1, spec.labels.length);
    const rowStep = plotH / rows;
    const yTicks: ChartTick[] = spec.labels.map((lbl, idx) => ({
      value: idx,
      pos: round2(plotY + rowStep * (idx + 0.5)),
      label: truncateAxisLabel(lbl, 18),
    }));

    const bars: ChartBarPrimitive[] = [];
    const hitTargets: ChartHitTarget[] = [];
    const activeCount = Math.max(1, activeSeriesIndices.length);

    for (let i = 0; i < spec.labels.length; i++) {
      const rowTop = plotY + i * rowStep;
      const groupPad = Math.max(3, rowStep * 0.16);
      const groupH = Math.max(6, rowStep - groupPad * 2);
      const items: ChartHitReadoutItem[] = [];
      let posAcc = 0;
      let negAcc = 0;

      for (let aIdx = 0; aIdx < activeSeriesIndices.length; aIdx++) {
        const sIdx = entryAt(activeSeriesIndices, aIdx);
        const s = entryAt(spec.series, sIdx);
        const val = s.values[i] ?? null;
        if (val === null) continue;
        const formattedValue = formatChartValue(val, spec.unit, s.valuePrefix, s.valueSuffix);
        items.push({
          name: s.name,
          value: formattedValue,
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
        });

        let x0: number;
        let x1: number;
        let by: number;
        let bh: number;

        if (spec.type === "stacked-bar") {
          const base = val >= 0 ? posAcc : negAcc;
          const next = base + val;
          if (val >= 0) posAcc = next;
          else negAcc = next;
          x0 = xOf(base);
          x1 = xOf(next);
          by = round2(rowTop + groupPad);
          bh = round2(groupH);
        } else {
          x0 = zeroX;
          x1 = xOf(val);
          const barGap = activeCount > 1 ? 2 : 0;
          bh = round2(Math.max(4, (groupH - barGap * (activeCount - 1)) / activeCount));
          by = round2(rowTop + groupPad + aIdx * (bh + barGap));
        }

        const bx = round2(Math.min(x0, x1));
        const bw = round2(Math.max(1.5, Math.abs(x1 - x0)));
        bars.push({
          x: bx,
          y: by,
          width: bw,
          height: bh,
          rx: Math.min(3, bh / 2),
          seriesIndex: sIdx,
          pointIndex: i,
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
          label: spec.labels[i] ?? `#${i + 1}`,
          seriesName: s.name,
          value: val,
          formattedValue,
          valueLabelX: round2(val >= 0 ? bx + bw + 5 : bx - 5),
          valueLabelY: round2(by + bh / 2 + 4),
          valueLabelAnchor: val >= 0 ? "start" : "end",
        });
      }

      if (items.length > 0) {
        hitTargets.push({
          id: `row-${i}`,
          x: plotX,
          y: round2(rowTop),
          width: plotW,
          height: round2(rowStep),
          focusX: round2(plotX + plotW / 2),
          focusY: round2(rowTop + rowStep / 2),
          seriesIndex: activeSeriesIndices[0] ?? 0,
          pointIndex: i,
          title: spec.labels[i] ?? `#${i + 1}`,
          items,
        });
      }
    }

    return {
      type: spec.type,
      orientation: "horizontal",
      width,
      height,
      viewBox: `0 0 ${width} ${height}`,
      plotArea: { x: plotX, y: plotY, width: plotW, height: plotH },
      xTicks,
      yTicks,
      gridLines,
      bars,
      lines: [],
      slices: [],
      scatterPoints: [],
      legend,
      hitTargets,
    };
  }

  // Cartesian vertical layout (bar, grouped-bar, stacked-bar, line, area, scatter)
  const padTop = 18;
  const padRight = 18;
  const padBottom = spec.xLabel ? 44 : 32;

  if (spec.type === "scatter") {
    let xMin = Infinity;
    let xMax = -Infinity;
    let yMin = Infinity;
    let yMax = -Infinity;
    for (const sIdx of activeSeriesIndices) {
      for (const pt of spec.series[sIdx]?.points ?? []) {
        if (pt.x < xMin) xMin = pt.x;
        if (pt.x > xMax) xMax = pt.x;
        if (pt.y < yMin) yMin = pt.y;
        if (pt.y > yMax) yMax = pt.y;
      }
    }
    if (!Number.isFinite(xMin)) {
      xMin = 0;
      xMax = 1;
      yMin = 0;
      yMax = 1;
    }
    const xScale = computeNiceTicks(xMin, xMax, 5);
    const yScale = computeNiceTicks(yMin, yMax, 5);
    const yTickLabels = yScale.values.map((v) => formatChartValue(v, spec.unit));
    const padLeft = Math.min(86, Math.max(44, Math.max(...yTickLabels.map((l) => l.length)) * 7 + 14));
    const plotX = padLeft;
    const plotY = padTop;
    const plotW = Math.max(80, width - padLeft - padRight);
    const plotH = Math.max(60, height - padTop - padBottom);

    const xSpan = xScale.max - xScale.min || 1;
    const ySpan = yScale.max - yScale.min || 1;
    const xOf = (v: number) => round2(plotX + ((v - xScale.min) / xSpan) * plotW);
    const yOf = (v: number) => round2(plotY + plotH - ((v - yScale.min) / ySpan) * plotH);

    const xTicks: ChartTick[] = xScale.values.map((v) => ({
      value: v,
      pos: xOf(v),
      label: formatChartValue(v),
    }));
    const yTicks: ChartTick[] = yScale.values.map((v, idx) => ({
      value: v,
      pos: yOf(v),
      label: yTickLabels[idx] ?? String(v),
    }));
    const gridLines: ChartGridLine[] = [
      ...yTicks.map((t) => ({ x1: plotX, y1: t.pos, x2: round2(plotX + plotW), y2: t.pos })),
      ...xTicks.map((t) => ({ x1: t.pos, y1: plotY, x2: t.pos, y2: round2(plotY + plotH) })),
    ];

    const scatterPoints: ChartScatterPointPrimitive[] = [];
    const hitTargets: ChartHitTarget[] = [];

    for (const sIdx of activeSeriesIndices) {
      const s = entryAt(spec.series, sIdx);
      const pts = s.points ?? [];
      for (let pIdx = 0; pIdx < pts.length; pIdx++) {
        const pt = entryAt(pts, pIdx);
        const px = xOf(pt.x);
        const py = yOf(pt.y);
        const formattedX = formatChartValue(pt.x);
        const formattedY = formatChartValue(pt.y, spec.unit, s.valuePrefix, s.valueSuffix);
        const ptTitle = pt.label ?? `${s.name} #${pIdx + 1}`;
        scatterPoints.push({
          x: px,
          y: py,
          r: 4.5,
          seriesIndex: sIdx,
          pointIndex: pIdx,
          seriesName: s.name,
          label: ptTitle,
          xVal: pt.x,
          yVal: pt.y,
          formattedX,
          formattedY,
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
        });
        hitTargets.push({
          id: `scatter-${sIdx}-${pIdx}`,
          x: round2(px - 14),
          y: round2(py - 14),
          width: 28,
          height: 28,
          focusX: px,
          focusY: py,
          seriesIndex: sIdx,
          pointIndex: pIdx,
          title: ptTitle,
          items: [
            {
              name: s.name,
              value: `(${formattedX}, ${formattedY})`,
              ...(s.color ? { color: s.color } : {}),
              colorIndex: s.colorIndex,
            },
          ],
        });
      }
    }

    return {
      type: spec.type,
      orientation: "vertical",
      width,
      height,
      viewBox: `0 0 ${width} ${height}`,
      plotArea: { x: plotX, y: plotY, width: plotW, height: plotH },
      xTicks,
      yTicks,
      gridLines,
      bars: [],
      lines: [],
      slices: [],
      scatterPoints,
      legend,
      hitTargets,
    };
  }

  // Vertical Bar / Grouped-Bar / Stacked-Bar / Line / Area
  const isBarLike =
    spec.type === "bar" || spec.type === "grouped-bar" || spec.type === "stacked-bar";
  const includeZero = isBarLike || spec.type === "area";

  let minVal = includeZero ? 0 : Infinity;
  let maxVal = includeZero ? 0 : -Infinity;

  if (spec.type === "stacked-bar") {
    for (let i = 0; i < spec.labels.length; i++) {
      let posSum = 0;
      let negSum = 0;
      for (const sIdx of activeSeriesIndices) {
        const v = spec.series[sIdx]?.values[i] ?? null;
        if (v !== null) {
          if (v >= 0) posSum += v;
          else negSum += v;
        }
      }
      if (posSum > maxVal) maxVal = posSum;
      if (negSum < minVal) minVal = negSum;
    }
  } else {
    for (const sIdx of activeSeriesIndices) {
      for (const v of spec.series[sIdx]?.values ?? []) {
        if (v !== null) {
          if (v > maxVal) maxVal = v;
          if (v < minVal) minVal = v;
        }
      }
    }
  }
  if (!Number.isFinite(minVal) || !Number.isFinite(maxVal)) {
    minVal = 0;
    maxVal = 1;
  }

  const yScale = computeNiceTicks(minVal, maxVal, 5);
  const yTickLabels = yScale.values.map((v) => formatChartValue(v, spec.unit));
  const padLeft = Math.min(88, Math.max(44, Math.max(...yTickLabels.map((l) => l.length)) * 7 + 14));
  const plotX = padLeft;
  const plotY = padTop;
  const plotW = Math.max(80, width - padLeft - padRight);
  const plotH = Math.max(60, height - padTop - padBottom);

  const ySpan = yScale.max - yScale.min || 1;
  const yOf = (v: number) => round2(plotY + plotH - ((v - yScale.min) / ySpan) * plotH);
  const zeroY = yOf(Math.max(yScale.min, Math.min(yScale.max, 0)));

  const yTicks: ChartTick[] = yScale.values.map((v, idx) => ({
    value: v,
    pos: yOf(v),
    label: yTickLabels[idx] ?? String(v),
  }));
  const gridLines: ChartGridLine[] = yTicks.map((t) => ({
    x1: plotX,
    y1: t.pos,
    x2: round2(plotX + plotW),
    y2: t.pos,
  }));

  const count = Math.max(1, spec.labels.length);
  const maxXLabels = Math.max(2, Math.floor(plotW / 64));
  const labelStride = Math.max(1, Math.ceil(count / maxXLabels));
  const slotW = plotW / count;
  const xCenterOf = (i: number) =>
    isBarLike || count === 1
      ? round2(plotX + slotW * (i + 0.5))
      : round2(plotX + (i / (count - 1)) * plotW);

  const xTicks: ChartTick[] = [];
  for (let i = 0; i < count; i++) {
    if (i % labelStride === 0 || i === count - 1) {
      xTicks.push({
        value: i,
        pos: xCenterOf(i),
        label: truncateAxisLabel(spec.labels[i] ?? `#${i + 1}`, 14),
      });
    }
  }

  const bars: ChartBarPrimitive[] = [];
  const lines: ChartLinePrimitive[] = [];
  const hitTargets: ChartHitTarget[] = [];

  if (isBarLike) {
    const activeCount = Math.max(1, activeSeriesIndices.length);
    for (let i = 0; i < count; i++) {
      const slotLeft = plotX + i * slotW;
      const groupPad = Math.max(3, slotW * 0.16);
      const groupW = Math.max(6, slotW - groupPad * 2);
      const items: ChartHitReadoutItem[] = [];
      let posAcc = 0;
      let negAcc = 0;
      let topY = zeroY;

      for (let aIdx = 0; aIdx < activeSeriesIndices.length; aIdx++) {
        const sIdx = entryAt(activeSeriesIndices, aIdx);
        const s = entryAt(spec.series, sIdx);
        const val = s.values[i] ?? null;
        if (val === null) continue;
        const formattedValue = formatChartValue(val, spec.unit, s.valuePrefix, s.valueSuffix);
        items.push({
          name: s.name,
          value: formattedValue,
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
        });

        let bx: number;
        let bw: number;
        let y0: number;
        let y1: number;

        if (spec.type === "stacked-bar") {
          const base = val >= 0 ? posAcc : negAcc;
          const next = base + val;
          if (val >= 0) posAcc = next;
          else negAcc = next;
          y0 = yOf(base);
          y1 = yOf(next);
          bx = round2(slotLeft + groupPad);
          bw = round2(groupW);
        } else {
          const barGap = activeCount > 1 ? 2 : 0;
          bw = round2(Math.max(3, (groupW - barGap * (activeCount - 1)) / activeCount));
          bx = round2(slotLeft + groupPad + aIdx * (bw + barGap));
          y0 = zeroY;
          y1 = yOf(val);
        }

        const by = round2(Math.min(y0, y1));
        const bh = round2(Math.max(1.5, Math.abs(y1 - y0)));
        if (by < topY) topY = by;

        bars.push({
          x: bx,
          y: by,
          width: bw,
          height: bh,
          rx: Math.min(3, bw / 2),
          seriesIndex: sIdx,
          pointIndex: i,
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
          label: spec.labels[i] ?? `#${i + 1}`,
          seriesName: s.name,
          value: val,
          formattedValue,
          valueLabelX: round2(bx + bw / 2),
          valueLabelY: round2(val >= 0 ? Math.max(plotY + 10, by - 4) : Math.min(plotY + plotH - 2, by + bh + 11)),
          valueLabelAnchor: "middle",
        });
      }

      if (items.length > 0) {
        hitTargets.push({
          id: `col-${i}`,
          x: round2(slotLeft),
          y: plotY,
          width: round2(slotW),
          height: plotH,
          focusX: xCenterOf(i),
          focusY: topY,
          seriesIndex: activeSeriesIndices[0] ?? 0,
          pointIndex: i,
          title: spec.labels[i] ?? `#${i + 1}`,
          items,
        });
      }
    }
  } else {
    // Line / Area
    for (const sIdx of activeSeriesIndices) {
      const s = entryAt(spec.series, sIdx);
      const pts: ChartLinePointPrimitive[] = [];
      const strokeSegments: string[] = [];
      const areaSegments: string[] = [];
      let segPoints: Array<{ x: number; y: number }> = [];

      const flushSegment = () => {
        if (segPoints.length === 0) return;
        const cmd = segPoints
          .map((p, idx) => `${idx === 0 ? "M" : "L"}${p.x} ${p.y}`)
          .join(" ");
        strokeSegments.push(cmd);
        if (spec.type === "area") {
          const first = entryAt(segPoints, 0);
          const last = entryAt(segPoints, segPoints.length - 1);
          areaSegments.push(`${cmd} L${last.x} ${zeroY} L${first.x} ${zeroY} Z`);
        }
        segPoints = [];
      };

      for (let i = 0; i < count; i++) {
        const val = s.values[i] ?? null;
        if (val === null) {
          flushSegment();
          continue;
        }
        const px = xCenterOf(i);
        const py = yOf(val);
        segPoints.push({ x: px, y: py });
        pts.push({
          x: px,
          y: py,
          pointIndex: i,
          label: spec.labels[i] ?? `#${i + 1}`,
          value: val,
          formattedValue: formatChartValue(val, spec.unit, s.valuePrefix, s.valueSuffix),
        });
      }
      flushSegment();

      lines.push({
        seriesIndex: sIdx,
        seriesName: s.name,
        ...(s.color ? { color: s.color } : {}),
        colorIndex: s.colorIndex,
        strokePath: strokeSegments.join(" "),
        ...(spec.type === "area" && areaSegments.length > 0
          ? { areaPath: areaSegments.join(" ") }
          : {}),
        points: pts,
      });
    }

    const colW = count === 1 ? plotW : plotW / count;
    for (let i = 0; i < count; i++) {
      const items: ChartHitReadoutItem[] = [];
      let focusY = plotY + plotH / 2;
      let hasFocus = false;
      for (const sIdx of activeSeriesIndices) {
        const s = entryAt(spec.series, sIdx);
        const val = s.values[i] ?? null;
        if (val === null) continue;
        if (!hasFocus) {
          focusY = yOf(val);
          hasFocus = true;
        }
        items.push({
          name: s.name,
          value: formatChartValue(val, spec.unit, s.valuePrefix, s.valueSuffix),
          ...(s.color ? { color: s.color } : {}),
          colorIndex: s.colorIndex,
        });
      }
      if (items.length > 0) {
        const cx = xCenterOf(i);
        hitTargets.push({
          id: `pt-${i}`,
          x: round2(Math.max(plotX, cx - colW / 2)),
          y: plotY,
          width: round2(colW),
          height: plotH,
          focusX: cx,
          focusY,
          seriesIndex: activeSeriesIndices[0] ?? 0,
          pointIndex: i,
          title: spec.labels[i] ?? `#${i + 1}`,
          items,
        });
      }
    }
  }

  return {
    type: spec.type,
    orientation: "vertical",
    width,
    height,
    viewBox: `0 0 ${width} ${height}`,
    plotArea: { x: plotX, y: plotY, width: plotW, height: plotH },
    xTicks,
    yTicks,
    gridLines,
    bars,
    lines,
    slices: [],
    scatterPoints: [],
    legend,
    hitTargets,
  };
}
