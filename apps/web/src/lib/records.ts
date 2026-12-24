// Reading untyped values (wire payloads, stored JSON, bridge messages) as plain objects.

/** The value when it is a plain object (not null, not an array), else null. */
export function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

/** A plain object: not null and not an array (asRecord). */
export function isRecord(value: unknown): value is Record<string, unknown> {
  return asRecord(value) !== null;
}

/** The trimmed string when the value is a string with any non-space character, else null. */
export function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}
