/** Where this phone registers its native push token for a Pen-paired machine (Pen `PUT /v1/push/devices/{id}`). */
export interface PenPushTarget {
  readonly baseUrl: string;
  readonly accountId: string;
}

// Same rule as GoatPen's checkAccountId and Pen's validAccountID.
const ACCOUNT_ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]", "::1"]);

function pushBaseUrl(value: unknown): string | null {
  if (typeof value !== "string" || value.trim() === "") return null;
  let url: URL;
  try {
    url = new URL(value.trim());
  } catch {
    return null;
  }
  if (url.username !== "" || url.password !== "" || url.search !== "" || url.hash !== "") return null;
  if (url.protocol === "http:") {
    if (!LOOPBACK.has(url.hostname.toLowerCase())) return null;
  } else if (url.protocol !== "https:") {
    return null;
  }
  return url.toString().replace(/\/+$/, "");
}

/** A push target from an untrusted source (a host frame or app config); anything invalid is no target. */
export function parsePenPushTarget(value: unknown): PenPushTarget | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  const baseUrl = pushBaseUrl(record.baseUrl);
  const accountId = typeof record.accountId === "string" ? record.accountId.trim() : "";
  if (baseUrl === null || !ACCOUNT_ID.test(accountId) || accountId.includes("..")) return null;
  return { baseUrl, accountId };
}

/** The build's fallback target, `expo.extra.goatPenPush: { baseUrl, accountId }`. */
export function configPenPushTarget(extra: unknown): PenPushTarget | null {
  if (typeof extra !== "object" || extra === null) return null;
  return parsePenPushTarget((extra as Record<string, unknown>).goatPenPush);
}

const ENTITLEMENT = /^[A-Za-z0-9_.-]{1,8192}$/;

/**
 * The relay entitlement JWT in a machine's push advertisement (`push.entitlement`), or null. Only a host frame carries
 * one, never the app config. A secret: kept in memory only, never stored or logged.
 */
export function parsePenPushEntitlement(value: unknown): string | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const entitlement = (value as Record<string, unknown>).entitlement;
  return typeof entitlement === "string" && ENTITLEMENT.test(entitlement) ? entitlement : null;
}
