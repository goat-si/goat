// Pure, zero-dependency structured chart-json parser, streaming partial-JSON repairer,
// and deterministic SVG geometry layout engine shared across Web and Mobile.

export const CHART_JSON_MAX_BYTES = 64 * 1024;
export const MAX_SERIES = 12;
export const MAX_POINTS = 500;
export const MAX_TOTAL_PRIMITIVES = 2400;
export const MAX_PIE_SLICES = 24;
export const MAX_TITLE_CHARS = 120;
export const MAX_LABEL_CHARS = 48;

export const CHART_COLOR_TOKENS = [
  "--chart-1",
  "--chart-2",
  "--chart-3",
  "--chart-4",
  "--chart-5",
  "--chart-6",
] as const;

export const CHART_DEFAULT_PALETTE_LIGHT = [
  "#2563eb",
  "#0d9488",
  "#d97706",
  "#9333ea",
  "#e11d48",
  "#65a30d",
] as const;

export const CHART_DEFAULT_PALETTE_DARK = [
  "#60a5fa",
  "#2dd4bf",
  "#fbbf24",
  "#c084fc",
  "#fb7185",
  "#a3e635",
] as const;

export type ChartJsonType =
  | "bar"
  | "grouped-bar"
  | "stacked-bar"
  | "line"
  | "area"
  | "pie"
  | "donut"
  | "scatter";

export type ChartOrientation = "vertical" | "horizontal";

export interface NormalizedChartPoint {
  readonly x: number;
  readonly y: number;
  readonly label?: string | undefined;
}

export interface NormalizedChartSeries {
  readonly name: string;
  readonly values: ReadonlyArray<number | null>;
  readonly points?: ReadonlyArray<NormalizedChartPoint> | undefined;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly valuePrefix?: string | undefined;
  readonly valueSuffix?: string | undefined;
}

export interface NormalizedChartSpec {
  readonly type: ChartJsonType;
  readonly orientation: ChartOrientation;
  readonly title?: string | undefined;
  readonly subtitle?: string | undefined;
  readonly footer?: string | undefined;
  readonly unit?: string | undefined;
  readonly xLabel?: string | undefined;
  readonly yLabel?: string | undefined;
  readonly showValues: boolean;
  readonly showLegend: boolean;
  readonly labels: ReadonlyArray<string>;
  readonly series: ReadonlyArray<NormalizedChartSeries>;
}

export type ChartJsonParseResult =
  | { readonly ok: true; readonly spec: NormalizedChartSpec; readonly repaired: boolean }
  | { readonly ok: false; readonly reason: string };

export interface ChartTick {
  readonly value: number;
  readonly pos: number;
  readonly label: string;
}

export interface ChartBarPrimitive {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly rx: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly label: string;
  readonly seriesName: string;
  readonly value: number;
  readonly formattedValue: string;
  readonly valueLabelX: number;
  readonly valueLabelY: number;
  readonly valueLabelAnchor: "start" | "middle" | "end";
}

export interface ChartLinePointPrimitive {
  readonly x: number;
  readonly y: number;
  readonly pointIndex: number;
  readonly label: string;
  readonly value: number;
  readonly formattedValue: string;
}

export interface ChartLinePrimitive {
  readonly seriesIndex: number;
  readonly seriesName: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly strokePath: string;
  readonly areaPath?: string | undefined;
  readonly points: ReadonlyArray<ChartLinePointPrimitive>;
}

export interface ChartSlicePrimitive {
  readonly index: number;
  readonly label: string;
  readonly value: number;
  readonly percentage: number;
  readonly formattedValue: string;
  readonly path: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly centroidX: number;
  readonly centroidY: number;
  readonly startAngle: number;
  readonly endAngle: number;
  readonly innerRadius: number;
  readonly outerRadius: number;
}

export interface ChartScatterPointPrimitive {
  readonly x: number;
  readonly y: number;
  readonly r: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly seriesName: string;
  readonly label: string;
  readonly xVal: number;
  readonly yVal: number;
  readonly formattedX: string;
  readonly formattedY: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartLegendEntry {
  readonly index: number;
  readonly name: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartHitReadoutItem {
  readonly name: string;
  readonly value: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartHitTarget {
  readonly id: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly focusX: number;
  readonly focusY: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly title: string;
  readonly items: ReadonlyArray<ChartHitReadoutItem>;
}

export interface ChartGridLine {
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
}

export interface ChartLayoutModel {
  readonly type: ChartJsonType;
  readonly orientation: ChartOrientation;
  readonly width: number;
  readonly height: number;
  readonly viewBox: string;
  readonly plotArea: {
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
  };
  readonly xTicks: ReadonlyArray<ChartTick>;
  readonly yTicks: ReadonlyArray<ChartTick>;
  readonly gridLines: ReadonlyArray<ChartGridLine>;
  readonly bars: ReadonlyArray<ChartBarPrimitive>;
  readonly lines: ReadonlyArray<ChartLinePrimitive>;
  readonly slices: ReadonlyArray<ChartSlicePrimitive>;
  readonly scatterPoints: ReadonlyArray<ChartScatterPointPrimitive>;
  readonly legend: ReadonlyArray<ChartLegendEntry>;
  readonly hitTargets: ReadonlyArray<ChartHitTarget>;
  readonly donutCenter?:
    | {
        readonly x: number;
        readonly y: number;
        readonly total: number;
        readonly formattedTotal: string;
      }
    | undefined;
}

export interface ChartLayoutOptions {
  readonly height?: number | undefined;
  readonly hiddenSeries?: ReadonlySet<number> | undefined;
}

const SAFE_HEX_COLOR_RE = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const BANNED_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const utf8Encoder = new TextEncoder();

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function toNullProtoDeep(value: unknown, depth = 0): unknown {
  if (depth > 32) return undefined;
  if (Array.isArray(value)) {
    return value.map((item) => toNullProtoDeep(item, depth + 1));
  }
  if (isPlainRecord(value)) {
    const out = Object.create(null) as Record<string, unknown>;
    for (const key of Object.keys(value)) {
      if (BANNED_KEYS.has(key)) continue;
      out[key] = toNullProtoDeep(value[key], depth + 1);
    }
    return out;
  }
  return value;
}

function safeJsonParse(raw: string): { ok: true; value: unknown } | { ok: false; error: string } {
  try {
    const parsed: unknown = JSON.parse(raw, (key, value: unknown) => {
      if (BANNED_KEYS.has(key)) return undefined;
      return value;
    });
    return { ok: true, value: toNullProtoDeep(parsed) };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : "Invalid JSON",
    };
  }
}

function sanitizeColor(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return SAFE_HEX_COLOR_RE.test(trimmed) ? trimmed : undefined;
}

function clampString(value: unknown, maxChars: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.replace(/\s+/g, " ").trim();
  if (!trimmed) return undefined;
  return trimmed.length > maxChars ? trimmed.slice(0, maxChars) : trimmed;
}

function readFiniteNumber(value: unknown): number | null {
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  if (typeof value === "string" && value.trim().length > 0) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function normalizeChartType(
  rawType: unknown,
  rawOrientation: unknown,
  rawLayout: unknown,
  rawHorizontal: unknown,
): { type: ChartJsonType; orientation: ChartOrientation } | null {
  if (typeof rawType !== "string") return null;
  const key = rawType.trim().toLowerCase().replace(/[_\s]+/g, "-");
  let type: ChartJsonType | null = null;
  let orientation: ChartOrientation = "vertical";

  switch (key) {
    case "bar":
    case "column":
      type = "bar";
      break;
    case "horizontal-bar":
    case "hbar":
      type = "bar";
      orientation = "horizontal";
      break;
    case "grouped-bar":
    case "grouped-column":
      type = "grouped-bar";
      break;
    case "stacked-bar":
    case "stacked-column":
      type = "stacked-bar";
      break;
    case "line":
      type = "line";
      break;
    case "area":
      type = "area";
      break;
    case "pie":
      type = "pie";
      break;
    case "donut":
    case "doughnut":
      type = "donut";
      break;
    case "scatter":
      type = "scatter";
      break;
    default:
      return null;
  }

  if (typeof rawOrientation === "string" && rawOrientation.trim().toLowerCase() === "horizontal") {
    orientation = "horizontal";
  } else if (rawHorizontal === true) {
    orientation = "horizontal";
  } else if (
    (type === "bar" || type === "grouped-bar" || type === "stacked-bar") &&
    typeof rawLayout === "string" &&
    rawLayout.trim().toLowerCase() === "vertical"
  ) {
    // charts_widget_v2 / Recharts convention: layout: "vertical" means horizontal bars.
    orientation = "horizontal";
  }

  if (type !== "bar" && type !== "grouped-bar" && type !== "stacked-bar") {
    orientation = "vertical";
  }

  return { type, orientation };
}

function isAsciiWhitespace(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d;
}

function countPrecedingBackslashes(text: string, idx: number): number {
  let count = 0;
  let j = idx - 1;
  while (j >= 0 && text.charCodeAt(j) === 0x5c /* \ */) {
    count += 1;
    j -= 1;
  }
  return count;
}

/**
 * Finds the matching unescaped opening `"` for the closing `"` at `closeQuoteIdx`
 * in strict O(n) worst-case time (each index visited at most once).
 */
function findMatchingOpenQuoteBackward(text: string, closeQuoteIdx: number): number {
  if ((countPrecedingBackslashes(text, closeQuoteIdx) & 1) === 1) return -1;
  let i = closeQuoteIdx - 1;
  while (i >= 0) {
    if (text.charCodeAt(i) === 0x22 /* " */) {
      const backslashes = countPrecedingBackslashes(text, i);
      if ((backslashes & 1) === 0) {
        return i;
      }
      i -= backslashes + 1;
      continue;
    }
    i -= 1;
  }
  return -1;
}

/** Strips a trailing dangling object key with colon (`[ , ] "key" :`) in strict O(n) time. */
function stripTrailingDanglingKeyColon(text: string): string {
  let end = text.length - 1;
  while (end >= 0 && isAsciiWhitespace(text.charCodeAt(end))) end -= 1;
  if (end < 0 || text.charCodeAt(end) !== 0x3a /* : */) return text;
  end -= 1;
  while (end >= 0 && isAsciiWhitespace(text.charCodeAt(end))) end -= 1;
  if (end < 0 || text.charCodeAt(end) !== 0x22 /* " */) return text;
  const openQuote = findMatchingOpenQuoteBackward(text, end);
  if (openQuote < 0) return text;
  let before = openQuote - 1;
  while (before >= 0 && isAsciiWhitespace(text.charCodeAt(before))) before -= 1;
  if (before >= 0 && text.charCodeAt(before) === 0x2c /* , */) {
    return text.slice(0, before);
  }
  if (before < 0 || text.charCodeAt(before) === 0x7b /* { */) {
    return text.slice(0, before + 1);
  }
  return text;
}

/** Strips a trailing bare object key string without colon (`{ "key"` or `, "key"`) in strict O(n) time. */
function stripTrailingBareObjectKey(text: string): string {
  let end = text.length - 1;
  while (end >= 0 && isAsciiWhitespace(text.charCodeAt(end))) end -= 1;
  if (end < 0 || text.charCodeAt(end) !== 0x22 /* " */) return text;
  const openQuote = findMatchingOpenQuoteBackward(text, end);
  if (openQuote < 0) return text;
  let before = openQuote - 1;
  while (before >= 0 && isAsciiWhitespace(text.charCodeAt(before))) before -= 1;
  if (before < 0) return text;
  const prevChar = text.charCodeAt(before);
  if (prevChar === 0x7b /* { */ || prevChar === 0x2c /* , */) {
    return text.slice(0, before + 1);
  }
  return text;
}

/**
 * O(n) partial-JSON repairer for streaming `chart-json` fences.
 * Closes open strings/arrays/objects and trims dangling commas, colons,
 * partial keys, or incomplete numeric/literal tokens.
 */
export function tryRepairPartialJson(raw: string): string | null {
  const input = raw.trim();
  if (input.length === 0 || (input[0] !== "{" && input[0] !== "[")) {
    return null;
  }

  const stack: Array<"{" | "["> = [];
  let inString = false;
  let escaped = false;

  for (let i = 0; i < input.length; i++) {
    const ch = input[i]!;
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
    } else if (ch === "{" || ch === "[") {
      stack.push(ch);
    } else if (ch === "}" || ch === "]") {
      const expected = ch === "}" ? "{" : "[";
      if (stack.length > 0 && stack[stack.length - 1] === expected) {
        stack.pop();
      }
    }
  }

  let candidate = input;
  if (inString) {
    if (escaped) {
      candidate = candidate.slice(0, -1);
    }
    candidate += '"';
  }

  // Strip trailing incomplete literals/numbers/colons/commas or dangling object key without value.
  for (let pass = 0; pass < 4; pass++) {
    const prev = candidate;
    candidate = candidate.trimEnd();
    // Trailing incomplete exponent or decimal point or minus sign (e.g. `12.`, `1e+`, `-`)
    candidate = candidate.replace(/(?:[,:\[]\s*)(?:-|-?\d+\.|-?\d+[eE][+-]?)$/, (m) => m[0]!);
    // Trailing partial keyword token (`tru`, `fa`, `nu`, `NaN`, etc.)
    candidate = candidate.replace(/(?:[,:\[]\s*)[a-zA-Z_]+$/, (m) => {
      const token = m.slice(1).trim();
      return token === "true" || token === "false" || token === "null" ? m : m[0]!;
    });
    // Trailing object key with colon and no value (`"foo":`) — strict O(n) backward scan
    candidate = stripTrailingDanglingKeyColon(candidate);
    // If inside an object and trailing token is a bare key string with no colon (`"foo"` right after `{` or `,`)
    if (stack.length > 0 && stack[stack.length - 1] === "{") {
      candidate = stripTrailingBareObjectKey(candidate);
    }
    // Trailing comma
    candidate = candidate.replace(/,\s*$/, "");
    if (candidate === prev) break;
  }

  // Re-scan container stack on the cleaned prefix so closers match exactly.
  const closeStack: Array<"{" | "["> = [];
  let sIn = false;
  let sEsc = false;
  for (let i = 0; i < candidate.length; i++) {
    const ch = candidate[i]!;
    if (sIn) {
      if (sEsc) sEsc = false;
      else if (ch === "\\") sEsc = true;
      else if (ch === '"') sIn = false;
      continue;
    }
    if (ch === '"') sIn = true;
    else if (ch === "{" || ch === "[") closeStack.push(ch);
    else if (ch === "}" || ch === "]") {
      const expected = ch === "}" ? "{" : "[";
      if (closeStack.length > 0 && closeStack[closeStack.length - 1] === expected) {
        closeStack.pop();
      }
    }
  }
  if (sIn) candidate += '"';

  for (let i = closeStack.length - 1; i >= 0; i--) {
    candidate += closeStack[i] === "{" ? "}" : "]";
  }

  return candidate;
}

function getOwn(obj: Record<string, unknown>, key: string): unknown {
  return Object.prototype.hasOwnProperty.call(obj, key) ? obj[key] : undefined;
}

function normalizeParsedSpec(rawObj: unknown): { ok: true; spec: NormalizedChartSpec } | { ok: false; reason: string } {
  if (!isPlainRecord(rawObj)) {
    return { ok: false, reason: "Chart JSON root must be an object" };
  }

  const meta = isPlainRecord(getOwn(rawObj, "meta"))
    ? (getOwn(rawObj, "meta") as Record<string, unknown>)
    : undefined;

  const typeInfo = normalizeChartType(
    getOwn(rawObj, "type") ?? getOwn(rawObj, "chartType"),
    getOwn(rawObj, "orientation"),
    getOwn(rawObj, "layout"),
    getOwn(rawObj, "horizontal"),
  );
  if (!typeInfo) {
    return { ok: false, reason: "Unsupported or missing chart type" };
  }

  const title = clampString(getOwn(rawObj, "title") ?? (meta ? getOwn(meta, "title") : undefined), MAX_TITLE_CHARS);
  const subtitle = clampString(
    getOwn(rawObj, "subtitle") ??
      getOwn(rawObj, "description") ??
      (meta ? getOwn(meta, "description") ?? getOwn(meta, "subtitle") : undefined),
    MAX_TITLE_CHARS,
  );
  const footer = clampString(getOwn(rawObj, "footer") ?? (meta ? getOwn(meta, "footer") : undefined), MAX_TITLE_CHARS);
  const unit = clampString(
    getOwn(rawObj, "unit") ??
      getOwn(rawObj, "valueSuffix") ??
      (meta ? getOwn(meta, "unit") : undefined),
    MAX_LABEL_CHARS,
  );
  const xLabel = clampString(
    getOwn(rawObj, "xLabel") ??
      getOwn(rawObj, "xAxisLabel") ??
      (meta ? getOwn(meta, "xAxisLabel") : undefined),
    MAX_LABEL_CHARS,
  );
  const yLabel = clampString(
    getOwn(rawObj, "yLabel") ??
      getOwn(rawObj, "yAxisLabel") ??
      (meta ? getOwn(meta, "yAxisLabel") : undefined),
    MAX_LABEL_CHARS,
  );

  const showValues = getOwn(rawObj, "showValues") === true;
  const explicitLegend = getOwn(rawObj, "showLegend");

  const rawData = Array.isArray(getOwn(rawObj, "data"))
    ? (getOwn(rawObj, "data") as unknown[]).filter(isPlainRecord)
    : undefined;
  const rawSeries = Array.isArray(getOwn(rawObj, "series"))
    ? (getOwn(rawObj, "series") as unknown[]).filter(isPlainRecord)
    : undefined;
  const rawSlices = Array.isArray(getOwn(rawObj, "slices"))
    ? (getOwn(rawObj, "slices") as unknown[]).filter(isPlainRecord)
    : undefined;

  const xKey =
    clampString(
      getOwn(rawObj, "xKey") ?? getOwn(rawObj, "nameKey") ?? getOwn(rawObj, "labelKey"),
      MAX_LABEL_CHARS,
    ) ?? undefined;
  const valueKey = clampString(getOwn(rawObj, "valueKey") ?? getOwn(rawObj, "yKey"), MAX_LABEL_CHARS) ?? undefined;

  let labels: string[] = [];
  const rawLabels = getOwn(rawObj, "labels");
  if (Array.isArray(rawLabels)) {
    labels = rawLabels.slice(0, MAX_POINTS).map((item, idx) => {
      if (typeof item === "string") return clampString(item, MAX_LABEL_CHARS) ?? `#${idx + 1}`;
      if (typeof item === "number" && Number.isFinite(item)) return String(item);
      return `#${idx + 1}`;
    });
  }

  let series: NormalizedChartSeries[] = [];

  if (typeInfo.type === "scatter") {
    if (rawSeries && rawSeries.length > 0) {
      const limitedSeries = rawSeries.slice(0, MAX_SERIES);
      const maxPtsPerSeries = Math.min(
        MAX_POINTS,
        Math.max(1, Math.floor(MAX_TOTAL_PRIMITIVES / Math.max(1, limitedSeries.length))),
      );
      for (let sIdx = 0; sIdx < limitedSeries.length; sIdx++) {
        const entry = limitedSeries[sIdx]!;
        const name = clampString(getOwn(entry, "name") ?? getOwn(entry, "label"), MAX_LABEL_CHARS) ?? `Series ${sIdx + 1}`;
        const color = sanitizeColor(getOwn(entry, "color"));
        const valuePrefix = clampString(getOwn(entry, "valuePrefix"), 16);
        const valueSuffix = clampString(getOwn(entry, "valueSuffix"), 16);
        const rawPoints = getOwn(entry, "points") ?? getOwn(entry, "data");
        const points: NormalizedChartPoint[] = [];
        if (Array.isArray(rawPoints)) {
          for (let pIdx = 0; pIdx < Math.min(rawPoints.length, maxPtsPerSeries); pIdx++) {
            const pt = rawPoints[pIdx];
            if (Array.isArray(pt) && pt.length >= 2) {
              const x = readFiniteNumber(pt[0]);
              const y = readFiniteNumber(pt[1]);
              if (x !== null && y !== null) points.push({ x, y });
            } else if (isPlainRecord(pt)) {
              const x = readFiniteNumber(getOwn(pt, xKey ?? "x"));
              const y = readFiniteNumber(getOwn(pt, valueKey ?? "y"));
              const ptLabel = clampString(getOwn(pt, "label") ?? getOwn(pt, "name"), MAX_LABEL_CHARS);
              if (x !== null && y !== null) {
                points.push(ptLabel ? { x, y, label: ptLabel } : { x, y });
              }
            }
          }
        }
        if (points.length > 0) {
          series.push({
            name,
            values: points.map((p) => p.y),
            points,
            ...(color ? { color } : {}),
            colorIndex: sIdx % CHART_COLOR_TOKENS.length,
            ...(valuePrefix ? { valuePrefix } : {}),
            ...(valueSuffix ? { valueSuffix } : {}),
          });
        }
      }
    } else if (rawData && rawData.length > 0) {
      const points: NormalizedChartPoint[] = [];
      for (let i = 0; i < Math.min(rawData.length, MAX_POINTS); i++) {
        const row = rawData[i]!;
        const x = readFiniteNumber(getOwn(row, xKey ?? "x"));
        const y = readFiniteNumber(getOwn(row, valueKey ?? "y"));
        const ptLabel = clampString(getOwn(row, "label") ?? getOwn(row, "name"), MAX_LABEL_CHARS);
        if (x !== null && y !== null) {
          points.push(ptLabel ? { x, y, label: ptLabel } : { x, y });
        }
      }
      if (points.length > 0) {
        series.push({
          name: yLabel ?? title ?? "Points",
          values: points.map((p) => p.y),
          points,
          colorIndex: 0,
        });
      }
    }
  } else if (rawData && rawData.length > 0) {
    // charts_widget_v2 table format: `data: Record<string, string|number>[]`
    const firstRow = rawData[0]!;
    const firstRowKeys = Object.keys(firstRow);
    const resolvedXKey =
      xKey ??
      firstRowKeys.find((k) => ["label", "name", "category", "x", "date", "month", "quarter"].includes(k.toLowerCase())) ??
      firstRowKeys.find((k) => typeof firstRow[k] === "string") ??
      firstRowKeys[0];

    const sliceLimit =
      typeInfo.type === "pie" || typeInfo.type === "donut"
        ? MAX_POINTS
        : Math.min(MAX_POINTS, MAX_TOTAL_PRIMITIVES);
    const rows = rawData.slice(0, sliceLimit);

    if (labels.length === 0 && resolvedXKey) {
      labels = rows.map((row, idx) => {
        const rawVal = getOwn(row, resolvedXKey);
        if (typeof rawVal === "string") return clampString(rawVal, MAX_LABEL_CHARS) ?? `#${idx + 1}`;
        if (typeof rawVal === "number" && Number.isFinite(rawVal)) return String(rawVal);
        return `#${idx + 1}`;
      });
    }

    if (rawSeries && rawSeries.length > 0) {
      const limitedSeries = rawSeries.slice(0, MAX_SERIES);
      const maxPtsPerSeries = Math.min(
        rows.length,
        MAX_POINTS,
        Math.max(1, Math.floor(MAX_TOTAL_PRIMITIVES / Math.max(1, limitedSeries.length))),
      );
      labels = labels.slice(0, maxPtsPerSeries);
      for (let sIdx = 0; sIdx < limitedSeries.length; sIdx++) {
        const entry = limitedSeries[sIdx]!;
        const dataKey = clampString(getOwn(entry, "dataKey") ?? getOwn(entry, "key"), MAX_LABEL_CHARS);
        const name =
          clampString(getOwn(entry, "name") ?? getOwn(entry, "label") ?? dataKey, MAX_LABEL_CHARS) ??
          `Series ${sIdx + 1}`;
        const color = sanitizeColor(getOwn(entry, "color"));
        const valuePrefix = clampString(getOwn(entry, "valuePrefix"), 16);
        const valueSuffix = clampString(getOwn(entry, "valueSuffix"), 16);
        const vals: Array<number | null> = [];
        for (let i = 0; i < maxPtsPerSeries; i++) {
          const row = rows[i]!;
          vals.push(dataKey ? readFiniteNumber(getOwn(row, dataKey)) : null);
        }
        series.push({
          name,
          values: vals,
          ...(color ? { color } : {}),
          colorIndex: sIdx % CHART_COLOR_TOKENS.length,
          ...(valuePrefix ? { valuePrefix } : {}),
          ...(valueSuffix ? { valueSuffix } : {}),
        });
      }
    } else {
      const resolvedValueKey =
        valueKey ??
        firstRowKeys.find((k) => k !== resolvedXKey && readFiniteNumber(firstRow[k]) !== null);
      if (resolvedValueKey) {
        const vals = rows.map((row) => readFiniteNumber(getOwn(row, resolvedValueKey)));
        series.push({
          name: yLabel ?? clampString(resolvedValueKey, MAX_LABEL_CHARS) ?? "Value",
          values: vals,
          colorIndex: 0,
        });
      }
    }
  } else if (rawSlices && rawSlices.length > 0 && (typeInfo.type === "pie" || typeInfo.type === "donut")) {
    const sliceLabels: string[] = [];
    const sliceVals: Array<number | null> = [];
    for (let i = 0; i < Math.min(rawSlices.length, MAX_POINTS); i++) {
      const slice = rawSlices[i]!;
      sliceLabels.push(clampString(getOwn(slice, "label") ?? getOwn(slice, "name"), MAX_LABEL_CHARS) ?? `#${i + 1}`);
      sliceVals.push(readFiniteNumber(getOwn(slice, "value")));
    }
    labels = sliceLabels;
    series.push({
      name: title ?? "Share",
      values: sliceVals,
      colorIndex: 0,
    });
  } else if (rawSeries && rawSeries.length > 0) {
    const limitedSeries = rawSeries.slice(0, MAX_SERIES);
    const maxPtsPerSeries = Math.min(
      MAX_POINTS,
      Math.max(1, Math.floor(MAX_TOTAL_PRIMITIVES / Math.max(1, limitedSeries.length))),
    );
    for (let sIdx = 0; sIdx < limitedSeries.length; sIdx++) {
      const entry = limitedSeries[sIdx]!;
      const name = clampString(getOwn(entry, "name") ?? getOwn(entry, "label"), MAX_LABEL_CHARS) ?? `Series ${sIdx + 1}`;
      const color = sanitizeColor(getOwn(entry, "color"));
      const valuePrefix = clampString(getOwn(entry, "valuePrefix"), 16);
      const valueSuffix = clampString(getOwn(entry, "valueSuffix"), 16);
      const rawVals = getOwn(entry, "values") ?? getOwn(entry, "data");
      const vals: Array<number | null> = [];
      if (Array.isArray(rawVals)) {
        for (let i = 0; i < Math.min(rawVals.length, maxPtsPerSeries); i++) {
          vals.push(readFiniteNumber(rawVals[i]));
        }
      }
      series.push({
        name,
        values: vals,
        ...(color ? { color } : {}),
        colorIndex: sIdx % CHART_COLOR_TOKENS.length,
        ...(valuePrefix ? { valuePrefix } : {}),
        ...(valueSuffix ? { valueSuffix } : {}),
      });
    }
    if (labels.length > maxPtsPerSeries) {
      labels = labels.slice(0, maxPtsPerSeries);
    }
  } else if (Array.isArray(getOwn(rawObj, "values"))) {
    const rawVals = getOwn(rawObj, "values") as unknown[];
    const maxPts = Math.min(rawVals.length, MAX_POINTS);
    const vals: Array<number | null> = [];
    for (let i = 0; i < maxPts; i++) {
      vals.push(readFiniteNumber(rawVals[i]));
    }
    const color = sanitizeColor(getOwn(rawObj, "color"));
    series.push({
      name: yLabel ?? title ?? "Value",
      values: vals,
      ...(color ? { color } : {}),
      colorIndex: 0,
    });
    if (labels.length > maxPts) {
      labels = labels.slice(0, maxPts);
    }
  }

  // Pie / donut normalization: clamp negatives to 0, merge tail > MAX_PIE_SLICES into "Other"
  if (typeInfo.type === "pie" || typeInfo.type === "donut") {
    const first = series[0];
    if (!first) {
      return { ok: false, reason: "Pie chart requires numeric values" };
    }
    const count = Math.max(labels.length, first.values.length);
    const pairs: Array<{ label: string; value: number }> = [];
    for (let i = 0; i < count; i++) {
      const v = first.values[i] ?? null;
      const clamped = v !== null && v > 0 ? v : 0;
      const lbl = labels[i] ?? `#${i + 1}`;
      pairs.push({ label: lbl, value: clamped });
    }
    const nonZero = pairs.filter((p) => p.value > 0);
    if (nonZero.length === 0) {
      return { ok: false, reason: "Pie chart has no positive values" };
    }
    let finalPairs = pairs;
    if (pairs.length > MAX_PIE_SLICES) {
      const head = pairs.slice(0, MAX_PIE_SLICES - 1);
      const otherTotal = pairs.slice(MAX_PIE_SLICES - 1).reduce((acc, item) => acc + item.value, 0);
      finalPairs = otherTotal > 0 ? [...head, { label: "Other", value: otherTotal }] : head;
    }
    labels = finalPairs.map((p) => p.label);
    series = [
      {
        ...first,
        values: finalPairs.map((p) => p.value),
      },
    ];
  } else if (typeInfo.type !== "scatter") {
    const maxLen = Math.min(
      MAX_POINTS,
      Math.max(labels.length, ...series.map((s) => s.values.length), 0),
    );
    if (maxLen === 0 || series.length === 0) {
      return { ok: false, reason: "Chart has no data series" };
    }
    while (labels.length < maxLen) {
      labels.push(`#${labels.length + 1}`);
    }
    if (labels.length > maxLen) {
      labels = labels.slice(0, maxLen);
    }
    series = series.map((s) => {
      if (s.values.length === maxLen) return s;
      const padded = s.values.slice(0, maxLen);
      while (padded.length < maxLen) padded.push(null);
      return { ...s, values: padded };
    });
  }

  // Ensure at least one finite numeric value exists
  const hasAnyValue =
    typeInfo.type === "scatter"
      ? series.some((s) => (s.points?.length ?? 0) > 0)
      : series.some((s) => s.values.some((v) => v !== null));
  if (!hasAnyValue) {
    return { ok: false, reason: "Chart contains no finite numeric values" };
  }

  const defaultLegend =
    typeInfo.type === "pie" || typeInfo.type === "donut" || series.length > 1;
  const showLegend = typeof explicitLegend === "boolean" ? explicitLegend : defaultLegend;

  return {
    ok: true,
    spec: {
      type: typeInfo.type,
      orientation: typeInfo.orientation,
      ...(title ? { title } : {}),
      ...(subtitle ? { subtitle } : {}),
      ...(footer ? { footer } : {}),
      ...(unit ? { unit } : {}),
      ...(xLabel ? { xLabel } : {}),
      ...(yLabel ? { yLabel } : {}),
      showValues,
      showLegend,
      labels,
      series,
    },
  };
}

export function parseChartJson(
  raw: string,
  opts?: { readonly streaming?: boolean | undefined },
): ChartJsonParseResult {
  if (typeof raw !== "string") {
    return { ok: false, reason: "Input must be a string" };
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: false, reason: "Empty chart-json block" };
  }
  if (utf8Encoder.encode(trimmed).byteLength > CHART_JSON_MAX_BYTES) {
    return { ok: false, reason: `Chart JSON exceeds ${CHART_JSON_MAX_BYTES} byte limit` };
  }

  const strict = safeJsonParse(trimmed);
  if (strict.ok) {
    const normalized = normalizeParsedSpec(strict.value);
    return normalized.ok ? { ok: true, spec: normalized.spec, repaired: false } : normalized;
  }

  if (opts?.streaming === true) {
    const repairedStr = tryRepairPartialJson(trimmed);
    if (repairedStr) {
      const repaired = safeJsonParse(repairedStr);
      if (repaired.ok) {
        const normalized = normalizeParsedSpec(repaired.value);
        if (normalized.ok) {
          return { ok: true, spec: normalized.spec, repaired: true };
        }
      }
    }
  }

  return { ok: false, reason: strict.error };
}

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
        const sIdx = activeSeriesIndices[aIdx]!;
        const s = spec.series[sIdx]!;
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
      const s = spec.series[sIdx]!;
      const pts = s.points ?? [];
      for (let pIdx = 0; pIdx < pts.length; pIdx++) {
        const pt = pts[pIdx]!;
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
        const sIdx = activeSeriesIndices[aIdx]!;
        const s = spec.series[sIdx]!;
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
      const s = spec.series[sIdx]!;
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
          const first = segPoints[0]!;
          const last = segPoints[segPoints.length - 1]!;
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
        const s = spec.series[sIdx]!;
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
