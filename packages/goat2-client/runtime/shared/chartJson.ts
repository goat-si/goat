import { entryAt } from "./entryAt.ts";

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
    const ch = input.charAt(i);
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
    candidate = candidate.replace(/(?:[,:\[]\s*)(?:-|-?\d+\.|-?\d+[eE][+-]?)$/, (m) => m.charAt(0));
    // Trailing partial keyword token (`tru`, `fa`, `nu`, `NaN`, etc.)
    candidate = candidate.replace(/(?:[,:\[]\s*)[a-zA-Z_]+$/, (m) => {
      const token = m.slice(1).trim();
      return token === "true" || token === "false" || token === "null" ? m : m.charAt(0);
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
    const ch = candidate.charAt(i);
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
        const entry = entryAt(limitedSeries, sIdx);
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
        const row = entryAt(rawData, i);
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
    const firstRow = entryAt(rawData, 0);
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
        const entry = entryAt(limitedSeries, sIdx);
        const dataKey = clampString(getOwn(entry, "dataKey") ?? getOwn(entry, "key"), MAX_LABEL_CHARS);
        const name =
          clampString(getOwn(entry, "name") ?? getOwn(entry, "label") ?? dataKey, MAX_LABEL_CHARS) ??
          `Series ${sIdx + 1}`;
        const color = sanitizeColor(getOwn(entry, "color"));
        const valuePrefix = clampString(getOwn(entry, "valuePrefix"), 16);
        const valueSuffix = clampString(getOwn(entry, "valueSuffix"), 16);
        const vals: Array<number | null> = [];
        for (let i = 0; i < maxPtsPerSeries; i++) {
          const row = entryAt(rows, i);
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
      const slice = entryAt(rawSlices, i);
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
      const entry = entryAt(limitedSeries, sIdx);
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
