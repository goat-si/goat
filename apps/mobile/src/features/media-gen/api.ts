// Hermes-safe Pen HTTP client for `/api/media-gen/*` on paired GOAT 2 hosts.
// Zero top-level Intl.PluralRules, structuredClone, URL.canParse, or WebCrypto calls.
import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import type {
  MediaCapabilitiesResponse,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
} from "@goat2/client";
import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";

export type MobileMediaPenFetchFn = typeof penAwareFetch;

function mediaEndpointUrl(path: string): string {
  return `http://${PEN_HTTP_HOST}${path}`;
}

async function requestMediaJson<T>(
  target: Goat2PenConnectionTarget,
  path: string,
  method: "GET" | "POST",
  body: unknown | undefined,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<T> {
  const res = await fetchFn(
    mediaEndpointUrl(path),
    {
      method,
      ...(signal ? { signal } : {}),
      headers:
        body !== undefined
          ? { Accept: "application/json", "Content-Type": "application/json" }
          : { Accept: "application/json" },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
    },
    globalThis.fetch,
    { target },
  );
  const raw: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    const rec =
      typeof raw === "object" && raw !== null && !Array.isArray(raw)
        ? (raw as Record<string, unknown>)
        : null;
    const nested =
      typeof rec?.error === "object" && rec.error !== null && !Array.isArray(rec.error)
        ? (rec.error as Record<string, unknown>)
        : null;
    const message =
      (typeof nested?.message === "string" && nested.message.trim()) ||
      (typeof rec?.message === "string" && rec.message.trim()) ||
      (typeof rec?.error === "string" && rec.error.trim()) ||
      `Request failed (${res.status})`;
    throw new Error(message);
  }
  return raw as T;
}

export function fetchMobileMediaCapabilities(
  target: Goat2PenConnectionTarget,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaCapabilitiesResponse> {
  return requestMediaJson<MediaCapabilitiesResponse>(
    target,
    "/api/media-gen/capabilities",
    "GET",
    undefined,
    fetchFn,
    signal,
  );
}

export function generateMobileImage(
  target: Goat2PenConnectionTarget,
  threadId: string,
  args: MediaGenerateImageArgs,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaGenerationResult> {
  return requestMediaJson<MediaGenerationResult>(
    target,
    "/api/media-gen/generate-image",
    "POST",
    { threadId, ...args },
    fetchFn,
    signal,
  );
}

export function editMobileImage(
  target: Goat2PenConnectionTarget,
  threadId: string,
  args: MediaEditImageArgs,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaGenerationResult> {
  return requestMediaJson<MediaGenerationResult>(
    target,
    "/api/media-gen/edit-image",
    "POST",
    { threadId, ...args },
    fetchFn,
    signal,
  );
}

export function generateMobileVideo(
  target: Goat2PenConnectionTarget,
  threadId: string,
  args: MediaGenerateVideoArgs,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaGenerationResult> {
  return requestMediaJson<MediaGenerationResult>(
    target,
    "/api/media-gen/generate-video",
    "POST",
    { threadId, ...args },
    fetchFn,
    signal,
  );
}
