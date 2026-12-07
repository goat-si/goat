// Adapted from Orca src/main/azure-devops/azure-devops-api-request.ts:1-210 @ 1ff2ea4ccf43
// (github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.): API version negotiation
// (7.1 -> 6.1 -> 5.1, then -preview), Basic/Bearer authorization and the REST URL shape.
// GOAT 2 changes: the token comes only from the request's admitted snapshot (never the
// environment), every URL is bound to that snapshot's origin and to one of two route families,
// redirects are never followed, Azure's sign-in answers (3xx, 203, HTML) read as unauthenticated,
// and bodies are bounded.
import { Buffer } from "node:buffer";
import type { AzureDevOpsRepoRef } from "./azure-devops-ref.ts";

const REQUEST_TIMEOUT_MS = 30_000;
export const MAX_JSON_BYTES = 16 * 1024 * 1024;
export const MAX_ZIP_BYTES = 64 * 1024 * 1024;
// Newest first: older on-prem Servers reject newer versions with VssVersionOutOfRangeException.
const API_VERSIONS: readonly string[] = ["7.1", "6.1", "5.1"];
// Each retry either lowers the version or adds -preview once, so this bounds negotiation.
const MAX_REQUEST_ATTEMPTS = API_VERSIONS.length + 1;
const MAX_NEGOTIATED_ORIGINS = 256;

// Origins that require the -preview suffix, and how far each origin has negotiated down.
const previewApiVersionOrigins = new Set<string>();
const apiVersionIndexByOrigin = new Map<string, number>();

/** @internal tests only */
export function resetAzureDevOpsApiVersions(): void {
  previewApiVersionOrigins.clear();
  apiVersionIndexByOrigin.clear();
}

function apiVersionFor(origin: string, preview: boolean): string {
  const version = API_VERSIONS[apiVersionIndexByOrigin.get(origin) ?? 0] ?? "7.1";
  return preview || previewApiVersionOrigins.has(origin) ? `${version}-preview` : version;
}

function errorTypeKey(body: string): unknown {
  try {
    const parsed: unknown = JSON.parse(body);
    return typeof parsed === "object" && parsed !== null && "typeKey" in parsed ? (parsed as { typeKey: unknown }).typeKey : null;
  } catch { return null; }
}

/** True when the rejected request should be retried with the newly negotiated version. */
function recordApiVersionRejection(url: URL, body: string): boolean {
  const typeKey = errorTypeKey(body);
  const requested = url.searchParams.get("api-version") ?? "";
  if (apiVersionIndexByOrigin.size >= MAX_NEGOTIATED_ORIGINS && !apiVersionIndexByOrigin.has(url.origin)) apiVersionIndexByOrigin.clear();
  if (previewApiVersionOrigins.size >= MAX_NEGOTIATED_ORIGINS && !previewApiVersionOrigins.has(url.origin)) previewApiVersionOrigins.clear();
  if (typeKey === "VssInvalidPreviewVersionException" && !requested.endsWith("-preview")) {
    previewApiVersionOrigins.add(url.origin);
    return true;
  }
  if (typeKey !== "VssVersionOutOfRangeException") return false;
  const next = API_VERSIONS.indexOf(requested.replace(/-preview$/, "")) + 1;
  if (next === 0 || next >= API_VERSIONS.length) return false;
  // Never move back up: a concurrent request may already have negotiated lower.
  apiVersionIndexByOrigin.set(url.origin, Math.max(next, apiVersionIndexByOrigin.get(url.origin) ?? 0));
  return true;
}

export type AzureRestFailure = "unauthenticated" | "forbidden" | "not_found" | "rate_limited" | "too_large" | "transport";

/** Value-free: neither the URL nor the token nor provider text is kept. */
export class AzureRestError extends Error {
  readonly code: AzureRestFailure;
  readonly retryAt: number | undefined;
  constructor(code: AzureRestFailure, retryAt?: number) {
    super(`Azure DevOps request failed: ${code}`);
    this.name = "AzureRestError";
    this.code = code;
    this.retryAt = retryAt;
  }
}

/**
 * az login hands out Entra ID access tokens (JWTs); everything else is a personal access token.
 * Azure takes a PAT as the password of Basic auth with an empty user name.
 */
export function azureAuthorization(token: string): string {
  if (!token || !/^[\x21-\x7e]+$/.test(token)) throw new AzureRestError("unauthenticated");
  return /^eyJ[\w-]*\.[\w-]+\.[\w-]*$/.test(token)
    ? `Bearer ${token}`
    : `Basic ${Buffer.from(`:${token}`).toString("base64")}`;
}

export type AzureRoute =
  /** Below the repository's project API base, for example "/_apis/git/repositories/r/pullRequests/1". */
  | { readonly kind: "project"; readonly path: string }
  /** Exactly <organization URL>/_apis/connectionData, the identity read. */
  | { readonly kind: "connectionData" };

export interface AzureRequestOptions {
  readonly searchParams?: Readonly<Record<string, string | number>>;
  readonly method?: "GET" | "POST" | "PATCH" | "PUT";
  /** A write: a refused API version is not retried (nothing is ever sent twice). */
  readonly mutation?: boolean;
  readonly body?: string;
  readonly accept?: "json" | "zip";
  /** Routes Azure only serves as -preview (policy evaluations). */
  readonly preview?: boolean;
}

export interface AzureCredential { readonly origin: string; readonly value: string }

function routeUrl(ref: AzureDevOpsRepoRef, credential: AzureCredential, route: AzureRoute, options: AzureRequestOptions): URL {
  const base = route.kind === "connectionData" ? ref.organizationUrl : ref.apiBaseUrl;
  const path = route.kind === "connectionData" ? "/_apis/connectionData" : route.path;
  if (!path.startsWith("/_apis/") || path.includes("?") || path.includes("#") || path.includes("\\") ||
      path.split("/").some((part) => part === "." || part === "..")) throw new AzureRestError("transport");
  const url = new URL(`${base.replace(/\/+$/, "")}${path}`);
  const basePath = new URL(base).pathname.replace(/\/+$/, "");
  // Bound to the snapshot origin and to the route family; percent-encoding may not climb out.
  if (url.origin !== credential.origin || url.username || url.password ||
      !(route.kind === "connectionData" ? url.pathname === `${basePath}/_apis/connectionData` : url.pathname.startsWith(`${basePath}/_apis/`))) {
    throw new AzureRestError("transport");
  }
  for (const [key, value] of Object.entries(options.searchParams ?? {})) url.searchParams.set(key, String(value));
  url.searchParams.set("api-version", apiVersionFor(url.origin, options.preview === true));
  return url;
}

async function readBounded(response: Response, limit: number): Promise<Uint8Array> {
  const length = Number(response.headers.get("content-length") ?? "");
  if (Number.isFinite(length) && length > limit) { await response.body?.cancel().catch(() => {}); throw new AzureRestError("too_large"); }
  if (!response.body) return new Uint8Array();
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      size += next.value.byteLength;
      if (size > limit) throw new AzureRestError("too_large");
      chunks.push(next.value);
    }
  } catch (error) {
    await reader.cancel().catch(() => {});
    throw error instanceof AzureRestError ? error : new AzureRestError("transport");
  }
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
  return bytes;
}

function retryAt(response: Response): number | undefined {
  const header = response.headers.get("retry-after");
  if (!header) return undefined;
  const seconds = Number(header);
  const at = Number.isFinite(seconds) ? Date.now() + Math.max(0, seconds) * 1000 : Date.parse(header);
  return Number.isSafeInteger(Math.trunc(at)) && at > Date.now() ? Math.trunc(at) : undefined;
}

function mediaType(response: Response): string {
  return (response.headers.get("content-type") ?? "").split(";", 1).join("").trim().toLowerCase();
}

/** One Azure DevOps REST call for the admitted snapshot. JSON routes answer text, the zip route bytes. */
export async function azureRequest(
  ref: AzureDevOpsRepoRef, credential: AzureCredential, route: AzureRoute, options: AzureRequestOptions & { readonly accept: "zip" },
  signal: AbortSignal, fetcher?: typeof fetch,
): Promise<Uint8Array>;
export async function azureRequest(
  ref: AzureDevOpsRepoRef, credential: AzureCredential, route: AzureRoute, options: AzureRequestOptions,
  signal: AbortSignal, fetcher?: typeof fetch,
): Promise<string>;
export async function azureRequest(
  ref: AzureDevOpsRepoRef, credential: AzureCredential, route: AzureRoute, options: AzureRequestOptions,
  signal: AbortSignal, fetcher: typeof fetch = fetch,
): Promise<string | Uint8Array> {
  const authorization = azureAuthorization(credential.value);
  const accept = options.accept ?? "json";
  for (let attempt = 1; ; attempt++) {
    if (signal.aborted) throw new AzureRestError("transport");
    const url = routeUrl(ref, credential, route, options);
    let response: Response;
    try {
      response = await fetcher(url, {
        method: options.method ?? "GET",
        redirect: "manual",
        signal: AbortSignal.any([signal, AbortSignal.timeout(REQUEST_TIMEOUT_MS)]),
        headers: {
          Accept: accept === "zip" ? "application/zip" : "application/json",
          Authorization: authorization,
          ...(options.body === undefined ? {} : { "Content-Type": "application/json" }),
        },
        ...(options.body === undefined ? {} : { body: options.body }),
      });
    } catch { throw new AzureRestError("transport"); }
    const status = response.status;
    if (status === 200 || status === 201) {
      const type = mediaType(response);
      if (accept === "zip" ? type !== "application/zip" : type !== "application/json") {
        // Azure's sign-in page answers 200 text/html to a token it does not accept.
        await response.body?.cancel().catch(() => {});
        throw new AzureRestError(type === "text/html" ? "unauthenticated" : "transport");
      }
      const bytes = await readBounded(response, accept === "zip" ? MAX_ZIP_BYTES : MAX_JSON_BYTES);
      if (accept === "zip") return bytes;
      try { return new TextDecoder("utf-8", { fatal: true }).decode(bytes); } catch { throw new AzureRestError("transport"); }
    }
    if (status === 400) {
      const body = new TextDecoder().decode(await readBounded(response, 64 * 1024).catch(() => new Uint8Array()));
      if (options.mutation !== true && attempt < MAX_REQUEST_ATTEMPTS && recordApiVersionRejection(url, body)) continue;
      throw new AzureRestError("transport");
    }
    await response.body?.cancel().catch(() => {});
    // 203 and redirects are Azure sending an unusable token to its sign-in page.
    if (status === 203 || status === 401 || (status >= 300 && status < 400) || status === 0) throw new AzureRestError("unauthenticated");
    if (status === 403) throw new AzureRestError("forbidden");
    if (status === 404) throw new AzureRestError("not_found");
    if (status === 429 || (status === 503 && response.headers.has("retry-after"))) throw new AzureRestError("rate_limited", retryAt(response));
    throw new AzureRestError("transport");
  }
}
