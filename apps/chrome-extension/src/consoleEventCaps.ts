// Bounds the text a page puts into console and exception events before they are queued and serialized for the host.
// Kept in step with crates/goat2-host-screen/src/direct_cdp/event_caps.rs.

/** UTF-16 units kept of one string. */
export const MAX_EVENT_STRING_UNITS = 64 * 1024;
/** What the values of one event may take together. After that a long string is left out whole and an array ends. */
export const MAX_EVENT_BUDGET = 1024 * 1024;
/** What every value takes from the budget besides its text. */
const VALUE_COST = 64;
/** A string up to this long (a type, an id) always stays. */
const SHORT_STRING_UNITS = 64;
const LEFT_OUT = "…[truncated]";

const CAPPED_METHODS: ReadonlySet<string> = new Set([
  "Runtime.consoleAPICalled",
  "Runtime.exceptionThrown",
  "Log.entryAdded",
]);

/** The first units of `text`, never half of a surrogate pair. */
function cut(text: string): string {
  if (text.length <= MAX_EVENT_STRING_UNITS) return text;
  const isPairSplit = (text.codePointAt(MAX_EVENT_STRING_UNITS - 1) ?? 0) > 0xffff;
  return text.slice(0, isPairSplit ? MAX_EVENT_STRING_UNITS - 1 : MAX_EVENT_STRING_UNITS);
}

/** The params of an event with its page-made text bounded. Params of other events come back as they are. */
export function capConsoleEvent(method: string, params: Record<string, unknown>): Record<string, unknown> {
  if (!CAPPED_METHODS.has(method)) return params;
  let left = MAX_EVENT_BUDGET;
  const capped = (value: unknown): unknown => {
    left -= VALUE_COST;
    if (typeof value === "string") {
      if (value.length <= SHORT_STRING_UNITS) return value;
      const kept = cut(value);
      // Never a shorter cut: what is left of a secret inside it could no longer be recognized and masked.
      if (kept.length > left) return LEFT_OUT;
      left -= kept.length;
      return kept;
    }
    if (Array.isArray(value)) {
      const kept: unknown[] = [];
      for (const item of value) {
        if (left <= 0) break;
        kept.push(capped(item));
      }
      return kept;
    }
    return value !== null && typeof value === "object" ? fieldsOf(value) : value;
  };
  const fieldsOf = (value: object): Record<string, unknown> =>
    Object.fromEntries(Object.entries(value).map(([key, field]) => [key, capped(field)]));
  return fieldsOf(params);
}
