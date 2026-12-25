// What a card shows of its artifact, out of the readable beginning of its text.
const MAX_BARS = 14;

/** The text without the title it usually starts with, which stands below the preview anyway. */
export function previewText(text: string, title: string): string {
  const start = text.replace(/^#{1,6} /, "");
  const rest = start.toLowerCase().startsWith(title.toLowerCase()) ? start.slice(title.length).trimStart() : start;
  return rest === "" ? start : rest;
}

/** A chart's own numbers as bar heights from 0 to 1. Null when the text is not a whole chart. */
export function chartPreviewBars(text: string): readonly number[] | null {
  let chart: unknown;
  try {
    chart = JSON.parse(text);
  } catch {
    return null;
  }
  const values = findNumbers(chart, 0);
  if (values === null || values.length < 2) return null;
  const top = Math.max(...values.map(Math.abs));
  if (!Number.isFinite(top) || top === 0) return null;
  return values.slice(0, MAX_BARS).map((value) => Math.abs(value) / top);
}

/** The first list of numbers in the chart: its values, or those of its first series. */
function findNumbers(value: unknown, depth: number): readonly number[] | null {
  if (depth > 4 || value === null || typeof value !== "object") return null;
  if (Array.isArray(value)) {
    if (value.length > 1 && value.every((one) => typeof one === "number")) return value as readonly number[];
    const points = value.map((one: unknown) => (one !== null && typeof one === "object" && !Array.isArray(one) ? Object.values(one).find((field) => typeof field === "number") : undefined));
    if (points.length > 1 && points.every((one) => one !== undefined)) return points as readonly number[];
  }
  for (const one of Object.values(value)) {
    const found = findNumbers(one, depth + 1);
    if (found) return found;
  }
  return null;
}
