// GOAT 2 seam (P3-R / Wave 2C): mint short-lived URLs for thread attachments (create_asset_url) and workspace files
// (workspace_asset_url) through the host (crates/goat2-host/src/assets), with strict URL/path scheme validation so
// javascript:, file:, vbscript:, or path traversal can never be rendered in <img>/<video> or lightbox previews.
// v1: AssetAccess createUrl through the environment (state/assets.ts @916b5ccc1b2) and resolveAssetUrl.
import type { AssetResource } from "@goat/contracts";
import type { NativeAppIconRef } from "@goat2/contracts-rs";
import type { HostClient, WorkspaceFileScope } from "../../../../host/client.ts";
import { hostHttpBase } from "../../../../host/hostHttpBase.ts";
import { hostedHttp, isHostedWeb } from "../../../../hosted/hostedHttp.ts";
import { findThreadCard, threadKeyParts } from "../../../../host/threadIdentity.ts";
import { effectiveThreadCwd } from "../../../../host/threadCwd.ts";
import { resolveToolOutputImageSource } from "./hostItems.ts";
export { hostHttpBase } from "../../../../host/hostHttpBase.ts";

export interface MintedAssetDimensions {
  readonly width: number;
  readonly height: number;
}

export interface MintedAssetUrl {
  readonly url: string;
  readonly expiresAt: number;
  readonly sourcePath?: string;
  readonly imageDimensions?: MintedAssetDimensions;
  readonly fileRevision?: string;
}

function parseAssetMetadata(raw: unknown): {
  readonly imageDimensions?: MintedAssetDimensions;
  readonly fileRevision?: string;
} {
  if (!raw || typeof raw !== "object") return {};
  const obj = raw as { imageDimensions?: unknown; fileRevision?: unknown };
  const dimsRaw = obj.imageDimensions;
  const dims =
    dimsRaw &&
    typeof dimsRaw === "object" &&
    typeof (dimsRaw as { width?: unknown }).width === "number" &&
    typeof (dimsRaw as { height?: unknown }).height === "number" &&
    Number.isFinite((dimsRaw as { width: number }).width) &&
    Number.isFinite((dimsRaw as { height: number }).height) &&
    (dimsRaw as { width: number }).width > 0 &&
    (dimsRaw as { height: number }).height > 0
      ? {
          width: (dimsRaw as { width: number }).width,
          height: (dimsRaw as { height: number }).height,
        }
      : undefined;
  const rev =
    typeof obj.fileRevision === "string" && obj.fileRevision.trim().length > 0
      ? obj.fileRevision.trim()
      : undefined;
  return {
    ...(dims ? { imageDimensions: dims } : {}),
    ...(rev ? { fileRevision: rev } : {}),
  };
}

const UNSAFE_SCHEME_RE = /^\s*(?:javascript|vbscript|file|data:text\/html|data:image\/svg\+xml)/i;
const SAFE_DATA_IMAGE_RE = /^data:image\/(?:png|jpeg|jpg|gif|webp|avif)(?:;[^,]*)?,/i;
const SAFE_DATA_VIDEO_RE = /^data:video\/(?:mp4|webm|ogg)(?:;[^,]*)?,/i;
const SAFE_DATA_AUDIO_RE = /^data:audio\/(?:mpeg|mp3|wav|x-wav|ogg|webm|aac|flac|mp4|m4a|opus)(?:;[^,]*)?,/i;
const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const ENCODED_UNSAFE_PATH_RE = /%(?:00|2f|5c)/i;
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;

/** The host's HTTP origin from its WebSocket URL (desktop preload or ?host=); null for the in-page fake host. */

/**
 * Validates that a URL is safe to bind to <img src>, <video src>, or <audio src>.
 * Allows http(s):, blob:, same-origin /api/assets/... paths, and safe raster image / video / audio data: URLs.
 * Rejects javascript:, vbscript:, file:, data:text/html, data:image/svg+xml, and malformed inputs.
 */
export function sanitizeMediaUrl(
  raw: string | null | undefined,
  kind: "image" | "video" | "audio" = "image",
): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (UNSAFE_SCHEME_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) {
    return null;
  }
  if (/^data:/i.test(trimmed)) {
    if (kind === "video") return SAFE_DATA_VIDEO_RE.test(trimmed) ? trimmed : null;
    if (kind === "audio") return SAFE_DATA_AUDIO_RE.test(trimmed) ? trimmed : null;
    return SAFE_DATA_IMAGE_RE.test(trimmed) ? trimmed : null;
  }
  if (/^blob:/i.test(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      return parsed.protocol === "blob:" ? trimmed : null;
    } catch {
      return null;
    }
  }
  if (trimmed.startsWith("/")) {
    return trimmed;
  }
  if (!HAS_SCHEME_RE.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

function hasUnsafeScheme(value: string): boolean {
  return HAS_SCHEME_RE.test(value) && !/^[a-zA-Z]:[\\/]/.test(value);
}

export function resolveSafeAbsoluteMediaPath(rawPath: string | null | undefined): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  const path = trimmed.split(/[?#]/, 1)[0] ?? "";
  const invalid = (s: string) => !s || CONTROL_CHAR_RE.test(s) || ENCODED_UNSAFE_PATH_RE.test(s) ||
    hasUnsafeScheme(s) || /^[\\/]{2}/.test(s) || s.replaceAll("\\", "/").split("/").includes("..");
  if (invalid(path)) return null;
  let decoded: string;
  try { decoded = decodeURIComponent(path); } catch { return null; }
  if (invalid(decoded)) return null;
  const normalized = decoded.replaceAll("\\", "/");
  const root = normalized.startsWith("/") ? "/" : normalized.match(/^[a-zA-Z]:\//)?.[0];
  if (!root) return null;
  const segments = normalized.slice(root.length).split("/").filter((s) => s && s !== ".");
  if (!segments.length) return null;
  const result = root + segments.join("/");
  return result.length <= 512 ? result : null;
}

/**
 * Normalizes a workspace file path into a safe relative path within `workspaceRoot`.
 * Rejects URL schemes (file:, javascript:, etc.), null bytes, control chars, malformed percent-escapes,
 * encoded path separators (%2f/%5c), absolute paths outside `workspaceRoot`, and `..` escapes (raw or decoded).
 */
export function resolveSafeWorkspaceRelativePath(
  rawPath: string | null | undefined,
  workspaceRoot: string | null | undefined,
): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  // Strip query/hash fragments before validating path segments.
  const withoutFragment = trimmed.split(/[?#]/, 1)[0] ?? "";
  if (!withoutFragment) return null;
  if (ENCODED_UNSAFE_PATH_RE.test(withoutFragment) || hasUnsafeScheme(withoutFragment)) {
    return null;
  }
  // Reject raw traversal segments before percent-decoding.
  if (withoutFragment.replaceAll("\\", "/").split("/").includes("..")) {
    return null;
  }
  let decoded: string;
  try {
    decoded = decodeURIComponent(withoutFragment);
  } catch {
    return null;
  }
  if (!decoded || CONTROL_CHAR_RE.test(decoded) || ENCODED_UNSAFE_PATH_RE.test(decoded) || hasUnsafeScheme(decoded)) {
    return null;
  }
  const normalized = decoded.replaceAll("\\", "/");
  let relative = normalized;
  const isAbsolute = normalized.startsWith("/") || /^[a-zA-Z]:\//.test(normalized);
  if (isAbsolute) {
    if (!workspaceRoot) return null;
    const normRoot = workspaceRoot.trim().replaceAll("\\", "/").replace(/\/+$/, "");
    if (!normRoot) return null;
    if (!normalized.startsWith(`${normRoot}/`)) return null;
    relative = normalized.slice(normRoot.length + 1);
  }
  const segments: string[] = [];
  for (const part of relative.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") return null;
    segments.push(part);
  }
  if (segments.length === 0) return null;
  return segments.join("/");
}

function resolveMintedUrl(relativeUrl: string, allowHtmlDataUrl: boolean): string | null {
  const trimmed = relativeUrl.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) {
    return null;
  }
  if (allowHtmlDataUrl && /^data:text\/html\b/i.test(trimmed)) {
    return trimmed;
  }
  if (/^data:/i.test(trimmed)) {
    return (
      sanitizeMediaUrl(trimmed, "image") ??
      sanitizeMediaUrl(trimmed, "video") ??
      sanitizeMediaUrl(trimmed, "audio")
    );
  }
  if (HAS_SCHEME_RE.test(trimmed)) {
    return sanitizeMediaUrl(trimmed, "image");
  }
  const base = hostHttpBase() ?? (typeof window !== "undefined" ? window.location.href : "http://127.0.0.1/");
  try {
    const resolved = new URL(trimmed, base);
    if (resolved.protocol !== "http:" && resolved.protocol !== "https:") return null;
    return resolved.toString();
  } catch {
    return null;
  }
}

const ACTIVE_BLOB_MIME_TYPES = new Set([
  "text/html",
  "application/xhtml+xml",
  "image/svg+xml",
  "text/xml",
  "application/xml",
]);

/** Revokes a `blob:` URL previously minted for hosted-web asset display. */
export function revokeMintedBlobUrl(url: string | null | undefined): void {
  if (url && url.startsWith("blob:") && typeof URL.revokeObjectURL === "function") {
    URL.revokeObjectURL(url);
  }
}

async function resolveHostedOrMintedUrl(relativeUrl: string, allowHtmlDataUrl: boolean): Promise<string | null> {
  const trimmed = relativeUrl.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) return null;
  if (!isHostedWeb() || /^data:/i.test(trimmed) || HAS_SCHEME_RE.test(trimmed)) {
    return resolveMintedUrl(trimmed, allowHtmlDataUrl);
  }
  const hosted = hostedHttp();
  if (!hosted || typeof URL.createObjectURL !== "function") return null;
  try {
    const resolved = new URL(trimmed, `${hosted.base}/`);
    if (resolved.origin !== hosted.base) return null;
    const response = await hosted.fetch(resolved.toString(), { method: "GET" });
    if (!response.ok) return null;
    const bytes = await response.arrayBuffer();
    const rawType = response.headers.get("content-type")?.trim() || "application/octet-stream";
    const baseType = rawType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
    const safeType = !allowHtmlDataUrl && ACTIVE_BLOB_MIME_TYPES.has(baseType)
      ? "application/octet-stream"
      : rawType;
    return URL.createObjectURL(new Blob([bytes], { type: safeType }));
  } catch {
    return null;
  }
}

/** One fresh URL for a thread attachment, or null when the host refuses (gone attachment, not connected). */
export async function mintThreadAssetUrl(client: HostClient, threadId: string, attachmentId: string): Promise<MintedAssetUrl | null> {
  const result = await client.command({ type: "create_asset_url", threadId, attachmentId });
  if (!result.ok) return null;
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveHostedOrMintedUrl(minted.relativeUrl, true);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt, ...parseAssetMetadata(minted) };
}

/** One fresh URL for a workspace file (images/videos in markdown or tool output), or null when unsafe/refused. */
export async function mintWorkspaceAssetUrl(
  client: HostClient,
  cwd: string,
  rawPath: string,
  scope?: WorkspaceFileScope,
): Promise<MintedAssetUrl | null> {
  const relativePath = resolveSafeWorkspaceRelativePath(rawPath, cwd);
  if (!relativePath) return null;
  const result = await client.workspaceAssetUrl(cwd, relativePath, scope);
  if (!result.ok) return null;
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveHostedOrMintedUrl(minted.relativeUrl, false);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt, sourcePath: relativePath, ...parseAssetMetadata(minted) };
}

/** Resolves and sanitizes a host-minted relative `/api/assets/...` URL or safe image `data:` URL for display. */
export function resolveAssetDisplayUrl(rawUrl: string): string | null {
  return resolveMintedUrl(rawUrl, false);
}

/** One fresh URL for a native desktop app icon PNG, or null when unavailable/refused. */
export async function mintNativeAppIconUrl(
  client: HostClient,
  app: NativeAppIconRef,
): Promise<MintedAssetUrl | null> {
  const result = await client.command({ type: "native_app_icon_url", app });
  if (!result.ok) return null;
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveHostedOrMintedUrl(minted.relativeUrl, false);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt };
}

/** One fresh capability URL for a cached surface tool icon PNG (site favicon or desktop app icon). */
export async function mintSurfaceIconUrl(
  client: HostClient,
  iconHash: string,
): Promise<MintedAssetUrl | null> {
  const result = await client.command({ type: "surface_icon_url", iconHash });
  if (!result.ok) return null;
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveHostedOrMintedUrl(minted.relativeUrl, false);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt };
}

function normalizeNativeAppIconRef(app: Extract<AssetResource, { _tag: "native-app-icon" }>["app"] | NativeAppIconRef): NativeAppIconRef | null {
  switch (app._tag) {
    case "app-path": {
      const path = app.path.trim();
      return path ? { _tag: "app-path", path } : null;
    }
    case "app-id": {
      const appId = app.appId.trim();
      return appId ? { _tag: "app-id", appId } : null;
    }
    case "bundle-id": {
      const bundleId = app.bundleId.trim();
      return bundleId ? { _tag: "bundle-id", bundleId } : null;
    }
    case "display-name": {
      const displayName = app.displayName.trim();
      return displayName ? { _tag: "display-name", displayName } : null;
    }
  }
}

/** Resolves any supported v1 AssetResource through GOAT 2's host asset RPCs. */
export async function mintAssetResourceUrl(
  client: HostClient,
  resource: AssetResource,
  ctx: {
    readonly threadId?: string | null;
    readonly cwd?: string | null;
    readonly forceRefresh?: boolean;
    readonly revision?: string | null;
  },
): Promise<MintedAssetUrl | null> {
  if (resource._tag === "attachment") {
    const threadId = ctx.threadId ?? null;
    if (!threadId) return null;
    return mintThreadAssetUrl(client, threadId, resource.attachmentId);
  }
  if (resource._tag === "workspace-file" || resource._tag === "media-file") {
    const cards = client.getSnapshot().state.cards;
    const contextualCard = findThreadCard(cards, ctx.threadId ?? resource.threadId);
    if (ctx.threadId && threadKeyParts(ctx.threadId) && !contextualCard) return null;
    const card = contextualCard?.id === resource.threadId ? contextualCard : findThreadCard(cards, resource.threadId);
    const cwd = ctx.cwd ?? (resource._tag === "media-file" ? effectiveThreadCwd(card) : null) ?? null;
    if (!cwd) return null;
    const scope = {
      threadId: card?.id ?? resource.threadId,
      ...(card?.machine ? { machine: card.machine } : {}),
    };
    if (resource._tag === "workspace-file" || resolveSafeWorkspaceRelativePath(resource.path, cwd)) {
      return mintWorkspaceAssetUrl(client, cwd, resource.path, scope);
    }
    if (ctx.threadId && contextualCard && contextualCard.id !== resource.threadId) return null;
    if (resource.hostOnly || !scope.threadId?.trim()) return null;
    const absPath = resolveSafeAbsoluteMediaPath(resource.path);
    if (!absPath) return null;
    // BD-217: If an absolute local image/media path lies inside another registered local project/workspace
    // root (outside the current thread's cwd), mint it against that matching workspace root first.
    if (!card?.machine) {
      const candidateRoots = new Set<string>();
      for (const other of Object.values(cards)) {
        if (other.machine) continue;
        const otherCwd = effectiveThreadCwd(other);
        if (otherCwd) candidateRoots.add(otherCwd);
      }
      const bestRoot = [...candidateRoots]
        .filter((root) => root !== cwd && resolveSafeWorkspaceRelativePath(absPath, root) !== null)
        .sort((a, b) => b.length - a.length)[0];
      if (bestRoot) {
        const crossProject = await mintWorkspaceAssetUrl(client, bestRoot, absPath);
        if (crossProject) return crossProject;
      }
    }
    const result = await client.workspaceAssetUrl(cwd, absPath, scope);
    if (!result.ok) return null;
    const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
    if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
    const url = await resolveHostedOrMintedUrl(minted.relativeUrl, false);
    return url ? { url, expiresAt: minted.expiresAt, sourcePath: absPath, ...parseAssetMetadata(minted) } : null;
  }
  if (resource._tag === "draft-workspace-file") {
    const cwd = resource.cwd || ctx.cwd || null;
    if (!cwd) return null;
    return mintWorkspaceAssetUrl(client, cwd, resource.path);
  }
  if (resource._tag === "tool-output-image") {
    const threadId = ctx.threadId || resource.threadId || null;
    if (!threadId) return null;
    const source = await resolveToolOutputImageSource(client, threadId, resource.itemId, resource.index, {
      ...(ctx.forceRefresh ? { forceRefresh: true } : {}),
      ...(ctx.revision !== undefined ? { revision: ctx.revision } : {}),
    });
    if (!source) return null;
    if (source.kind === "attachment") {
      return mintThreadAssetUrl(client, source.threadId, source.attachmentId);
    }
    const url = await resolveHostedOrMintedUrl(source.url, false);
    if (!url) return null;
    return { url, expiresAt: Date.now() + 3_600_000 };
  }
  if (resource._tag === "native-app-icon") {
    const ref = normalizeNativeAppIconRef(resource.app);
    if (!ref) return null;
    return mintNativeAppIconUrl(client, ref);
  }
  return null;
}
