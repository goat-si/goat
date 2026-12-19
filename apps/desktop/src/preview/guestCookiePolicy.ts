const CONTROL_CHAR_PATTERN = /[\u0000-\u001F\u007F]/;

export type GuestCookieSameSite = "unspecified" | "no_restriction" | "lax" | "strict";

export interface GuestCookieDetailInput {
  readonly url: string;
  readonly name: string;
  readonly value: string;
  readonly domain?: string | undefined;
  readonly path?: string | undefined;
  readonly secure?: boolean | undefined;
  readonly httpOnly?: boolean | undefined;
  readonly expirationDate?: number | undefined;
  readonly sameSite?: GuestCookieSameSite | undefined;
}

export interface ValidatedSetCookiesInput {
  readonly partition: string;
  readonly cookies: ReadonlyArray<GuestCookieDetailInput>;
}

const VALID_SAME_SITE = new Set<string>(["unspecified", "no_restriction", "lax", "strict"]);
const MAX_SET_COOKIES_BATCH = 250;

/**
 * Validates a `set-cookies` IPC payload: requires an explicit, registered browser partition
 * (never an implicit/default fallback) and restricts every cookie target URL to `http:` or `https:`.
 */
export function validateSetCookiesPayload(
  payload: unknown,
  isRegisteredPartition: (partition: string) => boolean,
): ValidatedSetCookiesInput {
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
    throw new Error("set-cookies payload must be an object with an explicit partition");
  }
  const input = payload as Record<string, unknown>;
  const partition = input["partition"];
  if (typeof partition !== "string" || partition.trim().length === 0 || partition.trim() !== partition) {
    throw new Error("set-cookies requires an explicit non-empty partition");
  }
  if (!isRegisteredPartition(partition)) {
    throw new Error(`set-cookies refused unregistered partition: ${partition}`);
  }
  const rawCookies = input["cookies"];
  if (!Array.isArray(rawCookies) || rawCookies.length === 0 || rawCookies.length > MAX_SET_COOKIES_BATCH) {
    throw new Error(`set-cookies requires 1..${MAX_SET_COOKIES_BATCH} cookie entries`);
  }
  const cookies: GuestCookieDetailInput[] = [];
  for (const item of rawCookies) {
    if (typeof item !== "object" || item === null || Array.isArray(item)) {
      throw new Error("set-cookies entry must be an object");
    }
    const entry = item as Record<string, unknown>;
    const url = entry["url"];
    if (typeof url !== "string" || CONTROL_CHAR_PATTERN.test(url)) {
      throw new Error("set-cookies cookie url must be an http(s) URL");
    }
    let parsed: URL;
    try {
      parsed = new URL(url);
    } catch {
      throw new Error("set-cookies cookie url must be a valid http(s) URL");
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      throw new Error(`set-cookies cookie url must use http: or https: (got ${parsed.protocol})`);
    }
    const name = entry["name"];
    const value = entry["value"];
    if (typeof name !== "string" || name.length === 0 || CONTROL_CHAR_PATTERN.test(name)) {
      throw new Error("set-cookies cookie name must be a non-empty string without control characters");
    }
    if (typeof value !== "string" || CONTROL_CHAR_PATTERN.test(value)) {
      throw new Error("set-cookies cookie value must be a string without control characters");
    }
    const domain = entry["domain"];
    if (domain !== undefined && (typeof domain !== "string" || CONTROL_CHAR_PATTERN.test(domain))) {
      throw new Error("set-cookies cookie domain must be a valid string");
    }
    const path = entry["path"];
    if (path !== undefined && (typeof path !== "string" || CONTROL_CHAR_PATTERN.test(path))) {
      throw new Error("set-cookies cookie path must be a valid string");
    }
    const secure = entry["secure"];
    if (secure !== undefined && typeof secure !== "boolean") {
      throw new Error("set-cookies cookie secure must be a boolean");
    }
    const httpOnly = entry["httpOnly"];
    if (httpOnly !== undefined && typeof httpOnly !== "boolean") {
      throw new Error("set-cookies cookie httpOnly must be a boolean");
    }
    const expirationDate = entry["expirationDate"];
    if (expirationDate !== undefined && (typeof expirationDate !== "number" || !Number.isFinite(expirationDate))) {
      throw new Error("set-cookies cookie expirationDate must be a finite number");
    }
    const sameSite = entry["sameSite"];
    if (sameSite !== undefined && (typeof sameSite !== "string" || !VALID_SAME_SITE.has(sameSite))) {
      throw new Error("set-cookies cookie sameSite is invalid");
    }
    cookies.push({
      url,
      name,
      value,
      ...(domain !== undefined ? { domain } : {}),
      ...(path !== undefined ? { path } : {}),
      ...(secure !== undefined ? { secure } : {}),
      ...(httpOnly !== undefined ? { httpOnly } : {}),
      ...(expirationDate !== undefined ? { expirationDate } : {}),
      ...(sameSite !== undefined ? { sameSite: sameSite as GuestCookieSameSite } : {}),
    });
  }
  return { partition, cookies };
}
