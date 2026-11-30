// Backend URL validation, normalization and verification URL mapping.
// Ported from GOAT v1 packages/provider-cursor/src/server/sdkBackend.ts:1-46.

export const PRODUCTION_CURSOR_BACKEND = "https://api2.cursor.sh";
export const PRODUCTION_CURSOR_VERIFICATION_URL = "https://api.cursor.com";

const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);

export class InvalidCursorBackendUrlError extends Error {
  constructor() {
    super("Invalid Cursor backend URL.");
    this.name = "InvalidCursorBackendUrlError";
  }
}

/**
 * Strictly validate and canonicalize a Cursor backend URL:
 * - Empty/undefined resolves to production (`https://api2.cursor.sh`).
 * - Requires `https:`, or `http:` only for loopback hosts (`127.0.0.1`, `localhost`, `[::1]`).
 * - Rejects embedded credentials (`username`/`password`), query strings (`search`) and fragments (`hash`).
 */
export function validateCursorBackendUrl(backend: string | undefined): string {
  const trimmed = backend?.trim();
  if (!trimmed) return PRODUCTION_CURSOR_BACKEND;
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    throw new InvalidCursorBackendUrlError();
  }
  const hostname = url.hostname.toLowerCase();
  const isHttps = url.protocol === "https:";
  const isLoopbackHttp = url.protocol === "http:" && LOOPBACK_HOSTS.has(hostname);
  if (!isHttps && !isLoopbackHttp) {
    throw new InvalidCursorBackendUrlError();
  }
  if (url.username !== "" || url.password !== "" || url.search !== "" || url.hash !== "") {
    throw new InvalidCursorBackendUrlError();
  }
  return `${url.protocol}//${url.host}${url.pathname.replace(/\/+$/, "")}`;
}

/** A Cursor backend URL as GOAT compares it: the production backend when unset, no trailing slash. */
export function normalizeCursorBackend(backend: string | undefined): string {
  return validateCursorBackendUrl(backend);
}

/** Which backend a URL names, for deciding where a credential may go: case and :443 do not matter. */
export function cursorBackendIdentity(backend: string | undefined): string {
  const value = backend?.trim() || PRODUCTION_CURSOR_BACKEND;
  try {
    const url = new URL(value);
    return `${url.protocol}//${url.host}${url.pathname.replace(/\/+$/, "")}`;
  } catch {
    return value.replace(/\/+$/, "");
  }
}

/** Whether two backend URLs name the same Cursor backend; unset means production. */
export function sameCursorBackend(a: string | undefined, b: string | undefined): boolean {
  return cursorBackendIdentity(a) === cursorBackendIdentity(b);
}

/** Where a sign-in's key is verified: Cursor's public API for production, else the validated backend. */
export function cursorVerificationUrl(backendUrl: string | undefined): string {
  const canonical = validateCursorBackendUrl(backendUrl);
  return canonical === PRODUCTION_CURSOR_BACKEND
    ? PRODUCTION_CURSOR_VERIFICATION_URL
    : canonical;
}
