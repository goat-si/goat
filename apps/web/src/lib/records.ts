import { isRecord } from "@goat2/client";

export { isRecord };

/** The value when it is a plain object (not null, not an array), else null. */
export function asRecord(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}

export function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}
