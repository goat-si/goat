import type {
  MediaCapabilitiesResponse,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
  MediaInputUploadResult,
  MediaLibraryItem,
  MediaLibraryPage,
  MediaLibraryUpdateArgs,
  MediaSaveOutputArgs,
  MediaSaveOutputResult,
} from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";

export interface MediaGenApiError {
  readonly code: string;
  readonly message: string;
  readonly status: number;
}

interface ResolvedEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

function resolveEndpoint(): ResolvedEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base, fetchFn: hosted.fetch, token: null };
  }
  const base = hostHttpBase();
  if (!base) return null;
  // Bound: a browser's fetch throws "Illegal invocation" when called as a method of another object.
  return { base, fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

export function isMediaGenApiAvailable(): boolean {
  return resolveEndpoint() !== null;
}

async function requestJson<T>(
  path: string,
  init: {
    readonly method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
    readonly body?: unknown;
    /** Sent as-is (an uploaded image) instead of JSON. */
    readonly raw?: { readonly bytes: Blob; readonly contentType: string } | undefined;
    readonly signal?: AbortSignal | undefined;
  },
): Promise<T> {
  const endpoint = resolveEndpoint();
  if (!endpoint) {
    const err: MediaGenApiError = {
      code: "no_host",
      message: "No connected host is available for media generation.",
      status: 0,
    };
    throw err;
  }
  const headers: Record<string, string> = { Accept: "application/json" };
  if (endpoint.token) {
    headers.Authorization = `Bearer ${endpoint.token}`;
  }
  if (init.raw) {
    headers["Content-Type"] = init.raw.contentType;
  } else if (init.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  const res = await endpoint.fetchFn(`${endpoint.base}${path}`, {
    method: init.method,
    headers,
    ...(init.signal ? { signal: init.signal } : {}),
    ...(init.raw ? { body: init.raw.bytes } : init.body !== undefined ? { body: JSON.stringify(init.body) } : {}),
  });
  const text = await res.text();
  let parsed: unknown = null;
  if (text.trim().length > 0) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }
  if (!res.ok) {
    const obj =
      typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>) : null;
    const nested =
      typeof obj?.error === "object" && obj.error !== null
        ? (obj.error as Record<string, unknown>)
        : null;
    const err: MediaGenApiError = {
      code:
        typeof nested?.code === "string"
          ? nested.code
          : typeof obj?.code === "string"
            ? obj.code
            : "request_failed",
      message:
        typeof nested?.message === "string"
          ? nested.message
          : typeof obj?.message === "string"
            ? obj.message
            : typeof obj?.error === "string"
              ? obj.error
              : `Request failed (${res.status})`,
      status: res.status,
    };
    throw err;
  }
  return parsed as T;
}

/** Appends `?machine=<nodeId>` (or `&machine=<nodeId>`) when targeting a remote fleet peer. */
export function withMachineQuery(path: string, machineId?: string | null): string {
  const trimmed = machineId?.trim();
  if (!trimmed) return path;
  const sep = path.includes("?") ? "&" : "?";
  return `${path}${sep}machine=${encodeURIComponent(trimmed)}`;
}

export function fetchMediaCapabilities(
  signal?: AbortSignal,
  machineId?: string | null,
): Promise<MediaCapabilitiesResponse> {
  return requestJson<MediaCapabilitiesResponse>(
    withMachineQuery("/api/media-gen/capabilities", machineId),
    { method: "GET", ...(signal ? { signal } : {}) },
  );
}

export function setMediaProviderEnabledViaApi(
  provider: string,
  enabled: boolean,
): Promise<MediaCapabilitiesResponse> {
  return requestJson<MediaCapabilitiesResponse>(
    `/api/media-gen/providers/${encodeURIComponent(provider)}`,
    { method: "PATCH", body: { enabled } },
  );
}

export function saveMediaProviderKeyViaApi(
  provider: string,
  apiKey: string,
): Promise<MediaCapabilitiesResponse> {
  return requestJson<MediaCapabilitiesResponse>(
    `/api/media-gen/providers/${encodeURIComponent(provider)}/key`,
    { method: "PUT", body: { apiKey } },
  );
}

export function deleteMediaProviderKeyViaApi(
  provider: string,
): Promise<MediaCapabilitiesResponse> {
  return requestJson<MediaCapabilitiesResponse>(
    `/api/media-gen/providers/${encodeURIComponent(provider)}/key`,
    { method: "DELETE" },
  );
}

export function generateImageViaApi(
  threadId: string | null,
  args: MediaGenerateImageArgs,
  signal?: AbortSignal,
  machineId?: string | null,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>(
    withMachineQuery("/api/media-gen/generate-image", machineId),
    {
      method: "POST",
      body: threadId ? { threadId, ...args } : args,
      ...(signal ? { signal } : {}),
    },
  );
}

export function editImageViaApi(
  threadId: string | null,
  args: MediaEditImageArgs,
  signal?: AbortSignal,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>("/api/media-gen/edit-image", {
    method: "POST",
    body: threadId ? { threadId, ...args } : args,
    ...(signal ? { signal } : {}),
  });
}

export function generateVideoViaApi(
  threadId: string | null,
  args: MediaGenerateVideoArgs,
  signal?: AbortSignal,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>("/api/media-gen/generate-video", {
    method: "POST",
    body: threadId ? { threadId, ...args } : args,
    ...(signal ? { signal } : {}),
  });
}

export function saveMediaOutputViaApi(
  threadId: string,
  args: Omit<MediaSaveOutputArgs, "threadId">,
  signal?: AbortSignal,
): Promise<MediaSaveOutputResult> {
  return requestJson<MediaSaveOutputResult>("/api/media-gen/save-output", {
    method: "POST",
    body: threadId ? { threadId, ...args } : args,
    ...(signal ? { signal } : {}),
  });
}

/** One page of the host's media library (`query` from buildMediaLibraryQuery, leading "?" included). */
export function fetchMediaLibraryViaApi(
  query: string,
  signal?: AbortSignal,
  machineId?: string | null,
): Promise<MediaLibraryPage> {
  return requestJson<MediaLibraryPage>(
    withMachineQuery(`/api/media-gen/library${query}`, machineId),
    { method: "GET", signal },
  );
}

/** The library item recorded for a chat thread's generated attachment, or null when it is not in the library. */
export async function fetchMediaLibraryItemForAttachment(
  attachmentId: string,
  threadId?: string | null,
  signal?: AbortSignal,
): Promise<MediaLibraryItem | null> {
  const params = [`attachmentId=${encodeURIComponent(attachmentId)}`];
  if (threadId) params.push(`threadId=${encodeURIComponent(threadId)}`);
  const page = await requestJson<MediaLibraryPage>(`/api/media-gen/library?${params.join("&")}`, { method: "GET", signal });
  return page.items[0] ?? null;
}

export function updateMediaLibraryItemViaApi(id: string, args: MediaLibraryUpdateArgs): Promise<MediaLibraryItem> {
  return requestJson<MediaLibraryItem>(`/api/media-gen/library/${encodeURIComponent(id)}`, { method: "PATCH", body: args });
}

export async function deleteMediaLibraryItemViaApi(id: string): Promise<void> {
  await requestJson<unknown>(`/api/media-gen/library/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/** Keeps a picked or pasted image on the host as a reference/mask input and returns its host path. */
export function uploadMediaInputViaApi(file: Blob, signal?: AbortSignal): Promise<MediaInputUploadResult> {
  return requestJson<MediaInputUploadResult>("/api/media-gen/inputs", {
    method: "POST",
    raw: { bytes: file, contentType: file.type || "application/octet-stream" },
    signal,
  });
}

/** Absolute URL for a host-relative capability path (`/api/media-gen/file/<token>`); null without a host. */
export function resolveMediaFileUrl(relative: string | null | undefined): string | null {
  if (!relative) return null;
  if (/^(https?:|blob:|data:)/.test(relative)) return relative;
  const endpoint = resolveEndpoint();
  return endpoint ? `${endpoint.base}${relative}` : null;
}

/** Downloads an item's full file under its suggested name (browser download; the desktop shell saves it). */
export async function downloadMediaItem(item: Pick<MediaLibraryItem, "url" | "fileName">): Promise<void> {
  const endpoint = resolveEndpoint();
  const href = resolveMediaFileUrl(item.url);
  if (!endpoint || !href) throw new Error("No connected host.");
  const res = await endpoint.fetchFn(href, { method: "GET" });
  if (!res.ok) throw new Error(`Download failed (${res.status})`);
  const blob = await res.blob();
  const objectUrl = URL.createObjectURL(blob);
  try {
    const anchor = document.createElement("a");
    anchor.href = objectUrl;
    anchor.download = item.fileName;
    anchor.rel = "noopener";
    document.body.append(anchor);
    anchor.click();
    anchor.remove();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(objectUrl), 30_000);
  }
}
