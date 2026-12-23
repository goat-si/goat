/** A value escaped for a CSS attribute selector (CSS.escape, or a quote-safe fallback where CSS.escape is missing). */
export function escapeAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}
