// Hermes-safe Pen HTTP client for `/api/media-gen/*` on paired GOAT 2 hosts.
// Zero top-level Intl.PluralRules, structuredClone, URL.canParse, or WebCrypto calls.
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type {
  MediaCapabilitiesResponse,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
  MediaLibraryItem,
  MediaLibraryPage,
  MediaLibraryUpdateArgs,
  MediaInputUploadResult,
} from "@goat2/client";
import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";

export type MobileMediaPenFetchFn = typeof penAwareFetch;

function mediaEndpointUrl(path: string): string {
  return `http://${PEN_HTTP_HOST}${path}`;
}

async function requestMediaJson<T>(
  target: Goat2PenConnectionTarget,
  path: string,
  method: "GET" | "POST" | "PUT" | "PATCH",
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
  return readMediaResponse<T>(res);
}

async function readMediaResponse<T>(res: Response): Promise<T> {
  if (res.ok && res.status !== 204) return await res.json() as T;
  const raw: unknown = res.status === 204 ? null : await res.json().catch(() => null);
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

export interface MobileMediaLibraryQuery {
  readonly attachmentId?: string;
  readonly threadId?: string;
  readonly kind?: "image" | "video";
  readonly saved?: boolean;
  readonly cursor?: string;
  readonly limit?: number;
}

export function fetchMobileMediaLibrary(
  target: Goat2PenConnectionTarget,
  query: MobileMediaLibraryQuery = {},
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaLibraryPage> {
  const params = new URLSearchParams();
  if (query.attachmentId !== undefined) params.set("attachmentId", query.attachmentId);
  if (query.threadId !== undefined) params.set("threadId", query.threadId);
  if (query.kind !== undefined) params.set("kind", query.kind);
  if (query.saved !== undefined) params.set("saved", String(query.saved));
  if (query.cursor !== undefined) params.set("cursor", query.cursor);
  if (query.limit !== undefined) params.set("limit", String(query.limit));
  const suffix = params.toString();
  return requestMediaJson(target, `/api/media-gen/library${suffix ? `?${suffix}` : ""}`, "GET", undefined, fetchFn, signal);
}

export function updateMobileMediaItem(
  target: Goat2PenConnectionTarget,
  id: string,
  args: MediaLibraryUpdateArgs,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaLibraryItem> {
  return requestMediaJson(target, `/api/media-gen/library/${encodeURIComponent(id)}`, "PATCH", args, fetchFn, signal);
}

export async function deleteMobileMediaItem(
  target: Goat2PenConnectionTarget,
  id: string,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<void> {
  await requestMediaJson(target, `/api/media-gen/library/${encodeURIComponent(id)}/delete`, "POST", undefined, fetchFn, signal);
}

export async function uploadMobileMediaInput(
  target: Goat2PenConnectionTarget,
  bytes: Uint8Array,
  mimeType: "image/png" | "image/jpeg" | "image/webp" | "image/gif",
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaInputUploadResult> {
  const res = await fetchFn(mediaEndpointUrl("/api/media-gen/inputs"), {
    method: "POST",
    headers: { Accept: "application/json", "Content-Type": mimeType },
    body: bytes as unknown as BodyInit,
    ...(signal ? { signal } : {}),
  }, globalThis.fetch, { target });
  return readMediaResponse<MediaInputUploadResult>(res);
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

export function setMobileMediaProviderEnabled(
  target: Goat2PenConnectionTarget,
  provider: string,
  enabled: boolean,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaCapabilitiesResponse> {
  return requestMediaJson<MediaCapabilitiesResponse>(
    target,
    `/api/media-gen/providers/${encodeURIComponent(provider)}`,
    "PATCH",
    { enabled },
    fetchFn,
    signal,
  );
}

export function saveMobileMediaProviderKey(
  target: Goat2PenConnectionTarget,
  provider: string,
  apiKey: string,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaCapabilitiesResponse> {
  return requestMediaJson<MediaCapabilitiesResponse>(
    target,
    `/api/media-gen/providers/${encodeURIComponent(provider)}/key`,
    "PUT",
    { apiKey },
    fetchFn,
    signal,
  );
}

export function deleteMobileMediaProviderKey(
  target: Goat2PenConnectionTarget,
  provider: string,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MediaCapabilitiesResponse> {
  return requestMediaJson<MediaCapabilitiesResponse>(
    target,
    `/api/media-gen/providers/${encodeURIComponent(provider)}/key/delete`,
    "POST",
    undefined,
    fetchFn,
    signal,
  );
}

export function generateMobileImage(
  target: Goat2PenConnectionTarget,
  threadId: string | undefined,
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
  threadId: string | undefined,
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
  threadId: string | undefined,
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

export interface MobileBotAvatarUploadResult {
  readonly avatarPath: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
}

export async function uploadMobileBotAvatar(
  target: Goat2PenConnectionTarget,
  bytes: Uint8Array,
  mimeType: "image/png" | "image/jpeg" | "image/webp" | "image/gif",
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MobileBotAvatarUploadResult> {
  const res = await fetchFn(
    mediaEndpointUrl("/api/bots/avatars"),
    {
      method: "POST",
      headers: { Accept: "application/json", "Content-Type": mimeType },
      body: bytes as unknown as BodyInit,
      ...(signal ? { signal } : {}),
    },
    globalThis.fetch,
    { target },
  );
  return readMediaResponse<MobileBotAvatarUploadResult>(res);
}

export function adoptMobileMediaAsBotAvatar(
  target: Goat2PenConnectionTarget,
  libraryItemId: string,
  fetchFn: MobileMediaPenFetchFn = penAwareFetch,
  signal?: AbortSignal,
): Promise<MobileBotAvatarUploadResult> {
  return requestMediaJson<MobileBotAvatarUploadResult>(
    target,
    "/api/bots/avatars/from-media",
    "POST",
    { libraryItemId },
    fetchFn,
    signal,
  );
}
