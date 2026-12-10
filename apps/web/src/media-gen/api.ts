import type {
  MediaCapabilitiesResponse,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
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
  return { base, fetchFn: fetch, token: hostAuthToken() };
}

export function isMediaGenApiAvailable(): boolean {
  return resolveEndpoint() !== null;
}

async function requestJson<T>(
  path: string,
  init: { readonly method: "GET" | "POST"; readonly body?: unknown },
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
  if (init.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  const res = await endpoint.fetchFn(`${endpoint.base}${path}`, {
    method: init.method,
    headers,
    ...(init.body !== undefined ? { body: JSON.stringify(init.body) } : {}),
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

export function fetchMediaCapabilities(): Promise<MediaCapabilitiesResponse> {
  return requestJson<MediaCapabilitiesResponse>("/api/media-gen/capabilities", { method: "GET" });
}

export function generateImageViaApi(
  threadId: string,
  args: MediaGenerateImageArgs,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>("/api/media-gen/generate-image", {
    method: "POST",
    body: { threadId, ...args },
  });
}

export function editImageViaApi(
  threadId: string,
  args: MediaEditImageArgs,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>("/api/media-gen/edit-image", {
    method: "POST",
    body: { threadId, ...args },
  });
}

export function generateVideoViaApi(
  threadId: string,
  args: MediaGenerateVideoArgs,
): Promise<MediaGenerationResult> {
  return requestJson<MediaGenerationResult>("/api/media-gen/generate-video", {
    method: "POST",
    body: { threadId, ...args },
  });
}

export function saveMediaOutputViaApi(
  threadId: string,
  args: Omit<MediaSaveOutputArgs, "threadId">,
): Promise<MediaSaveOutputResult> {
  return requestJson<MediaSaveOutputResult>("/api/media-gen/save-output", {
    method: "POST",
    body: { threadId, ...args },
  });
}
