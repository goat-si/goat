import { useEffect, useState } from "react";
import { sanitizeBotAvatarPath } from "@goat2/bot-face";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import {
  fetchHostedAssetBlobUrl,
  hostedHttp,
  isHostedWeb,
  onClearHostedAssetBlobs,
  onHostedHttpReady,
} from "../hosted/hostedHttp.ts";
import { withMachineQuery } from "../media-gen/api.ts";
import { webT } from "../i18n/index.ts";

export interface BotAvatarUploadResult {
  readonly avatarPath: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
}

export interface BotAvatarApiError {
  readonly code: string;
  readonly message: string;
  readonly status: number;
}

export const BOT_AVATAR_MAX_BYTES = 5 * 1024 * 1024;
export const BOT_AVATAR_ALLOWED_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"] as const;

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
  return { base, fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

export function isBotAvatarApiAvailable(): boolean {
  return resolveEndpoint() !== null;
}

/** Include the machine id for remote bots. Hosted browsers cannot load the virtual Pen origin in an <img>,
 * so this returns null there and callers need useBotAvatarSrc. */
export function resolveBotAvatarUrl(
  path: string | null | undefined,
  machineId?: string | null,
): string | null {
  const safe = sanitizeBotAvatarPath(path);
  if (!safe || isHostedWeb()) return null;
  const target = withMachineQuery(safe, machineId);
  const base = hostHttpBase();
  return base ? `${base}${target}` : target;
}

/** Hosted web fetches validated avatars through the encrypted Pen tunnel and creates same-origin blob URLs.
 * Drop revoked blobs on disconnect and retry on reconnect. */
export function useBotAvatarSrc(
  path: string | null | undefined,
  machineId?: string | null,
): string | null {
  const safe = sanitizeBotAvatarPath(path);
  const target = safe ? withMachineQuery(safe, machineId) : null;
  const hosted = isHostedWeb();
  const direct = hosted ? null : resolveBotAvatarUrl(safe, machineId);
  const [blob, setBlob] = useState<{ readonly key: string; readonly url: string | null } | null>(null);
  // ratchet-allow react-effect-hooks -- fetches validated bot avatars over the hosted Pen tunnel into same-origin blob URLs and reloads on reconnect.
  useEffect(() => {
    if (!hosted || !target) return;
    let alive = true;
    const load = () => {
      void fetchHostedAssetBlobUrl(target).then((url) => {
        if (alive) setBlob({ key: target, url });
      });
    };
    load();
    const unsubClear = onClearHostedAssetBlobs(() => {
      if (alive) setBlob(null);
    });
    const unsubReady = onHostedHttpReady(() => {
      if (alive) load();
    });
    return () => {
      alive = false;
      unsubClear();
      unsubReady();
    };
  }, [hosted, target]);
  if (!hosted) return direct;
  return target && blob && blob.key === target ? blob.url : null;
}

async function parseJsonOrThrow<T>(res: Response): Promise<T> {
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
    const obj = typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>) : null;
    const nested = typeof obj?.error === "object" && obj.error !== null ? (obj.error as Record<string, unknown>) : null;
    const err: BotAvatarApiError = {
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
              : webT("botHome.avatar.requestFailed", { status: res.status }),
      status: res.status,
    };
    throw err;
  }
  return parsed as T;
}

/** Uploads a local raster image file (PNG/JPEG/WebP/GIF, max 5 MiB) as a durable host bot avatar (optionally proxied to a remote machine). */
export async function uploadBotAvatarImage(
  file: Blob,
  signal?: AbortSignal,
  machineId?: string | null,
): Promise<BotAvatarUploadResult> {
  const endpoint = resolveEndpoint();
  if (!endpoint) {
    throw { code: "no_host", message: webT("botHome.avatar.noHost"), status: 0 } satisfies BotAvatarApiError;
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    "Content-Type": file.type || "application/octet-stream",
  };
  if (endpoint.token) headers.Authorization = `Bearer ${endpoint.token}`;
  const res = await endpoint.fetchFn(
    `${endpoint.base}${withMachineQuery("/api/bots/avatars", machineId)}`,
    {
      method: "POST",
      headers,
      body: file,
      ...(signal ? { signal } : {}),
    },
  );
  return parseJsonOrThrow<BotAvatarUploadResult>(res);
}

/** Promotes a generated Media Library item into a durable host bot avatar that outlives short-lived tokens. */
export async function adoptMediaItemAsBotAvatar(
  libraryItemId: string,
  signal?: AbortSignal,
  machineId?: string | null,
): Promise<BotAvatarUploadResult> {
  const endpoint = resolveEndpoint();
  if (!endpoint) {
    throw { code: "no_host", message: webT("botHome.avatar.noHost"), status: 0 } satisfies BotAvatarApiError;
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    "Content-Type": "application/json",
  };
  if (endpoint.token) headers.Authorization = `Bearer ${endpoint.token}`;
  const res = await endpoint.fetchFn(
    `${endpoint.base}${withMachineQuery("/api/bots/avatars/from-media", machineId)}`,
    {
      method: "POST",
      headers,
      body: JSON.stringify({ libraryItemId }),
      ...(signal ? { signal } : {}),
    },
  );
  return parseJsonOrThrow<BotAvatarUploadResult>(res);
}
