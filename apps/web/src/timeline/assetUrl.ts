// GOAT 2 seam (P3-R / Wave 2C): mint short-lived URLs for thread attachments (create_asset_url) and workspace files
// (workspace_asset_url) through the host (crates/goat2-host/src/assets), with strict URL/path scheme validation so
// javascript:, file:, vbscript:, or path traversal can never be rendered in <img>/<video> or lightbox previews.
// v1: AssetAccess createUrl through the environment (state/assets.ts @916b5ccc1b2) and resolveAssetUrl.
import type { AssetResource } from "@goat2/contracts";
import type { NativeAppIconRef } from "@goat2/contracts-rs";
import {
  resolveSafeAbsoluteMediaPath as resolveSharedSafeAbsoluteMediaPath,
  resolveSafeWorkspaceRelativePath as resolveSharedSafeWorkspaceRelativePath,
  type WorkspaceFileScope,
} from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { fetchHostedAssetBlobUrl, isHostedWeb } from "../hosted/hostedHttp.ts";
import { findThreadCard, resolveThreadOpenKey, threadKey } from "../host/threadIdentity.ts";
import { formatWorkspaceFileReadError } from "../files/fileReadError.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { resolveToolOutputImageSource } from "./hostItems.ts";
import { mintProjectLogoUrl } from "../assets/projectLogo.ts";
export { hostHttpBase } from "../host/hostHttpBase.ts";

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

export function resolveSafeAbsoluteMediaPath(rawPath: string | null | undefined): string | null {
  return resolveSharedSafeAbsoluteMediaPath(rawPath);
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
  return resolveSharedSafeWorkspaceRelativePath(rawPath, workspaceRoot);
}

/**
 * True when running on a non-HTTP desktop shell scheme (e.g. `goat2://` or `file://`) whose
 * host HTTP endpoint is not yet available; callers treat this as transient instead of caching failure.
 */
export function isWaitingForDesktopHostHttpBase(): boolean {
  if (isHostedWeb() || hostHttpBase() !== null) return false;
  if (typeof window === "undefined") return false;
  const protocol = window.location?.protocol;
  return protocol !== "http:" && protocol !== "https:";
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

async function resolveMintedUrlAsync(relativeUrl: string, allowHtmlDataUrl: boolean): Promise<string | null> {
  const trimmed = relativeUrl.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  if (trimmed.startsWith("//") || trimmed.startsWith("/\\") || trimmed.startsWith("\\/")) {
    return null;
  }
  if (!isHostedWeb()) {
    return resolveMintedUrl(trimmed, allowHtmlDataUrl);
  }
  if (allowHtmlDataUrl && /^data:text\/html\b/i.test(trimmed)) {
    return trimmed;
  }
  if (/^data:/i.test(trimmed) || HAS_SCHEME_RE.test(trimmed)) {
    return resolveMintedUrl(trimmed, allowHtmlDataUrl);
  }
  return fetchHostedAssetBlobUrl(trimmed);
}

/** One fresh URL for a thread attachment, or null when the host refuses (gone attachment, not connected). */
export async function mintThreadAssetUrl(
  client: HostClient,
  threadId: string,
  attachmentId: string,
  onFailure?: (reason: string) => void,
): Promise<MintedAssetUrl | null> {
  const result = await client.command({ type: "create_asset_url", threadId, attachmentId });
  if (!result.ok) {
    if (result.error?.reason) onFailure?.(result.error.reason);
    return null;
  }
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveMintedUrlAsync(minted.relativeUrl, true);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt, ...parseAssetMetadata(minted) };
}

/** One fresh URL for a workspace file (images/videos in markdown or tool output), or null when unsafe/refused. */
export async function mintWorkspaceAssetUrl(
  client: HostClient,
  cwd: string,
  rawPath: string,
  scope?: WorkspaceFileScope,
  onFileFailure?: (reason: string) => void,
): Promise<MintedAssetUrl | null> {
  const relativePath = resolveSafeWorkspaceRelativePath(rawPath, cwd);
  if (!relativePath) return null;
  const result = await client.workspaceAssetUrl(cwd, relativePath, scope);
  if (!result.ok) {
    if (result.error?.reason) onFileFailure?.(result.error.reason);
    return null;
  }
  const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
  if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
  const url = await resolveMintedUrlAsync(minted.relativeUrl, false);
  if (!url) return null;
  return { url, expiresAt: minted.expiresAt, sourcePath: relativePath, ...parseAssetMetadata(minted) };
}

/** Resolves and sanitizes a host-minted relative `/api/assets/...` URL or safe image `data:` URL for display. */
export function resolveAssetDisplayUrl(rawUrl: string): string | null {
  if (isHostedWeb() && rawUrl.trim().startsWith("/api/assets/")) {
    // On hosted web, relative `/api/assets/...` cannot load directly from Cloudflare Pages; callers
    // (such as NativeAppLogo) fall through to async minting over `hostedHttp()` into a `blob:` URL.
    return null;
  }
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
  const url = await resolveMintedUrlAsync(minted.relativeUrl, false);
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
  const url = await resolveMintedUrlAsync(minted.relativeUrl, false);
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
    readonly onFileFailure?: (reason: string) => void;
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
    // Resolve the owner once. A raw resource id inherits the context's machine, while a
    // scoped id must match both parts. Never switch cards based on a resource's id.
    const owner = ctx.threadId ?? resource.threadId;
    if (!owner.trim()) return null;
    const { key, ambiguous } = resolveThreadOpenKey(cards, owner, null);
    if (ambiguous) return null;
    const card = cards[key] ?? (key !== owner ? findThreadCard(cards, owner) : null);
    // Local store ids cannot contain a colon. Missing or malformed remote keys must never route locally.
    if (card ? threadKey(card.id, card.machine) !== key : key.includes(":")) return null;
    if (resource.threadId !== key && resource.threadId !== card?.id) return null;
    const cwd = ctx.cwd ?? (resource._tag === "media-file" ? effectiveThreadCwd(card) : null) ?? null;
    if (!cwd) return null;
    const scope = {
      threadId: card?.id ?? resource.threadId,
      ...(card?.machine ? { machine: card.machine } : {}),
    };
    if (resource._tag === "workspace-file" || resolveSafeWorkspaceRelativePath(resource.path, cwd)) {
      return mintWorkspaceAssetUrl(client, cwd, resource.path, scope, ctx.onFileFailure);
    }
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
    if (!result.ok) {
      if (result.error?.reason) ctx.onFileFailure?.(result.error.reason);
      if (card?.machine && result.error) throw new Error(formatWorkspaceFileReadError(result.error));
      return null;
    }
    const minted = (result.value as { assetUrl?: { relativeUrl?: unknown; expiresAt?: unknown } } | undefined)?.assetUrl;
    if (typeof minted?.relativeUrl !== "string" || typeof minted.expiresAt !== "number") return null;
    const url = await resolveMintedUrlAsync(minted.relativeUrl, false);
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
    const url = await resolveMintedUrlAsync(source.url, false);
    if (!url) return null;
    return { url, expiresAt: Date.now() + 3_600_000 };
  }
  if (resource._tag === "native-app-icon") {
    const ref = normalizeNativeAppIconRef(resource.app);
    if (!ref) return null;
    return mintNativeAppIconUrl(client, ref);
  }
  if (resource._tag === "project-favicon") {
    // The project's repository logo, found and read by assets/projectLogo.ts; null draws the row's folder icon.
    return mintProjectLogoUrl(client, resource.cwd, resource.path ?? null, (path) => mintWorkspaceAssetUrl(client, resource.cwd, path));
  }
  return null;
}
