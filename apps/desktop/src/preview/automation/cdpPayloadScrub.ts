// A bounded recursive scrub for raw CDP Network / Fetch / Storage payloads, run before an agent-visible record (the
// network ring behind tab.network, tab.exportHar and tab.analyze) reads them. The records already copy only chosen
// fields; this keeps cookie and credential fields out even when a reader starts walking more of the payload.
// - Cookie and raw header fields (associatedCookies, blockedCookies, exemptedCookies, cookies, headersText,
//   binary*Headers, postData, ...) are replaced whole by CDP_SCRUBBED.
// - Under any key, a Cookie / Set-Cookie / Authorization / Proxy-Authorization value is replaced by CDP_SCRUBBED; the
//   header name stays so readers can still list it.
// - Fail closed: a value nested deeper than CDP_SCRUB_MAX_DEPTH, a cycle back to an ancestor, a non-plain object, and
//   anything after CDP_SCRUB_MAX_NODES visited values become CDP_SCRUBBED. Work is linear in the payload's size.
// The input is never modified; shared (non-cyclic) subtrees are scrubbed once per place they appear.

export const CDP_SCRUBBED = "[redacted]";
/** Objects and arrays below this depth (the payload itself is depth 0) are replaced whole. */
export const CDP_SCRUB_MAX_DEPTH = 6;
/** Values visited per payload before everything else is replaced. */
export const CDP_SCRUB_MAX_NODES = 50_000;

/** Keys whose whole value is cookie data or raw header / body text (lower case). */
const DROPPED_KEYS: ReadonlySet<string> = new Set([
  "associatedcookies",
  "blockedcookies",
  "exemptedcookies",
  "cookies",
  "cookieline",
  "headerstext",
  "requestheaderstext",
  "binaryrequestheaders",
  "binaryresponseheaders",
  "postdata",
  "postdataentries",
]);

/** Header names whose value is a credential (lower case). */
const SENSITIVE_HEADERS: ReadonlySet<string> = new Set([
  "cookie",
  "cookie2",
  "set-cookie",
  "set-cookie2",
  "authorization",
  "proxy-authorization",
  "x-api-key",
  "api-key",
  "x-auth-token",
  "x-access-token",
  "x-csrf-token",
  "x-xsrf-token",
  "x-session-token",
  "sec-websocket-protocol",
]);

const isPlainObject = (value: object): boolean => {
  const proto = Object.getPrototypeOf(value) as unknown;
  return proto === Object.prototype || proto === null;
};

/** The payload with cookie and credential fields replaced (see the header). */
export function scrubCdpPayload(payload: unknown): unknown {
  let budget = CDP_SCRUB_MAX_NODES;
  const ancestors = new WeakSet<object>();
  const walk = (value: unknown, depth: number): unknown => {
    if (--budget < 0) return CDP_SCRUBBED;
    if (value === null || typeof value === "number" || typeof value === "boolean" || typeof value === "string") return value;
    if (typeof value !== "object") return CDP_SCRUBBED;
    if (depth > CDP_SCRUB_MAX_DEPTH || ancestors.has(value)) return CDP_SCRUBBED;
    if (!Array.isArray(value) && !isPlainObject(value)) return CDP_SCRUBBED;
    ancestors.add(value);
    try {
      // Once the budget is spent the rest of a wide array or object collapses into one marker (no per-item work).
      if (Array.isArray(value)) {
        const out: unknown[] = [];
        for (const item of value) {
          if (budget <= 0) {
            out.push(CDP_SCRUBBED);
            break;
          }
          out.push(walk(item, depth + 1));
        }
        return out;
      }
      const out: Record<string, unknown> = {};
      for (const key in value) {
        if (!Object.prototype.hasOwnProperty.call(value, key)) continue;
        if (budget <= 0) {
          out[key] = CDP_SCRUBBED;
          break;
        }
        const item = (value as Record<string, unknown>)[key];
        const lower = key.toLowerCase();
        out[key] = DROPPED_KEYS.has(lower) || SENSITIVE_HEADERS.has(lower) ? CDP_SCRUBBED : walk(item, depth + 1);
      }
      return out;
    } finally {
      ancestors.delete(value);
    }
  };
  return walk(payload, 0);
}
