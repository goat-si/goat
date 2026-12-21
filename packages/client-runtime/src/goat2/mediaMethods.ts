import {
  AssetAttachmentNotFoundError,
  AssetPreviewTypeValidationError,
  AssetWorkspaceAssetInspectionError,
  AssetWorkspaceAssetNotFoundError,
  AssetWorkspaceContextNotFoundError,
  AssetWorkspacePathValidationError,
  AttachmentUploadSigningKeyError,
  WS_METHODS,
  type AssetAccessError,
  type AssetCreateUrlInput,
  type AssetCreateUrlResult,
  type AssetImageDimensions,
  type AssetResource,
  type AttachmentCreateUploadUrlInput,
  type AttachmentCreateUploadUrlResult,
  type AttachmentDeleteInput,
} from "@goat2/contracts";
import { isKnownTurnItem, type AttachmentImageMimeType } from "@goat2/contracts-rs";
import {
  MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH,
  readToolOutputImage,
  toolOutputImageBlocks,
} from "@goat2/shared/toolOutput";
import { findProjectLogoPath, type ProjectLogoEntry } from "@goat2/shared/projectFavicon";
import * as Effect from "effect/Effect";
import { decodeScopedTurnItemId } from "./threadProjection.ts";
import {
  getGoat2AttachmentThread,
  getGoat2ThreadCwd,
  type Goat2Wire,
} from "./threadRegistry.ts";
import { Goat2CommandError } from "./wire.ts";

export const GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD = "goat2.inlineToolOutputImage" as const;
export const GOAT2_SURFACE_ICON_URL_METHOD = "goat2.surfaceIconUrl" as const;

export type Goat2SurfaceIconUrlResult =
  | { readonly status: "ok"; readonly relativeUrl: string; readonly expiresAt: number }
  | { readonly status: "unavailable" };

export interface Goat2SurfaceIconUrlInput {
  readonly iconHash: string;
}

export type Goat2InlineToolOutputImageResult =
  | { readonly status: "inline"; readonly dataUrl: string; readonly mimeType: string }
  | { readonly status: "unavailable" }
  | { readonly status: "error" };

export interface Goat2InlineToolOutputImageInput {
  readonly threadId: string;
  readonly itemId: string;
  readonly index: number;
}

const MAX_CACHED_INLINE_TOOL_IMAGE_ITEMS = 32;
const BASE64_CHARS_RE = /^[A-Za-z0-9+/=]+$/;
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const WINDOWS_DRIVE_RE = /^[a-zA-Z]:[\\/]/;
const MAX_ABSOLUTE_MEDIA_PATH_LENGTH = 512;

function hasUnsafeScheme(value: string): boolean {
  return HAS_SCHEME_RE.test(value) && !WINDOWS_DRIVE_RE.test(value);
}

function parseAssetUrlMetadata(raw: unknown): {
  readonly imageDimensions?: AssetImageDimensions;
  readonly fileRevision?: string;
} {
  if (!raw || typeof raw !== "object") return {};
  const record = raw as { readonly imageDimensions?: unknown; readonly fileRevision?: unknown };
  const dimsRaw = record.imageDimensions;
  const imageDimensions =
    dimsRaw &&
    typeof dimsRaw === "object" &&
    typeof (dimsRaw as { readonly width?: unknown }).width === "number" &&
    typeof (dimsRaw as { readonly height?: unknown }).height === "number" &&
    Number.isInteger((dimsRaw as { readonly width: number }).width) &&
    Number.isInteger((dimsRaw as { readonly height: number }).height) &&
    (dimsRaw as { readonly width: number }).width >= 1 &&
    (dimsRaw as { readonly height: number }).height >= 1
      ? {
          width: (dimsRaw as { readonly width: number }).width,
          height: (dimsRaw as { readonly height: number }).height,
        }
      : undefined;
  const fileRevision =
    typeof record.fileRevision === "string" && record.fileRevision.trim().length > 0
      ? record.fileRevision.trim().slice(0, 256)
      : undefined;
  return {
    ...(imageDimensions !== undefined ? { imageDimensions } : {}),
    ...(fileRevision !== undefined ? { fileRevision } : {}),
  };
}

/**
 * Normalizes a decoded workspace file path into a safe relative path within `workspaceRoot`.
 * Absolute paths inside `workspaceRoot` are relativized so the host routes them as workspace files
 * instead of thread-owned media blobs. Rejects control chars, URL schemes, UNC paths, `..`, and
 * absolute paths outside `workspaceRoot`.
 */
export function resolveSafeWorkspaceRelativePath(
  rawPath: string,
  workspaceRoot: string,
): string | null {
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed) || hasUnsafeScheme(trimmed)) return null;
  if (/^[\\/]{2}/.test(trimmed)) return null;
  const isWindows = WINDOWS_DRIVE_RE.test(trimmed);
  const normalized = trimmed.replaceAll("\\", "/");
  if (normalized.split("/").includes("..")) return null;

  let relative = normalized;
  const isAbsolute = normalized.startsWith("/") || isWindows;
  if (isAbsolute) {
    const trimmedRoot = workspaceRoot.trim();
    if (!trimmedRoot || CONTROL_CHAR_RE.test(trimmedRoot) || /^[\\/]{2}/.test(trimmedRoot)) {
      return null;
    }
    const rootIsWindows = WINDOWS_DRIVE_RE.test(trimmedRoot);
    if (isWindows !== rootIsWindows) return null;
    const normRoot = trimmedRoot.replaceAll("\\", "/").replace(/\/+$/, "");
    if (!normRoot) return null;
    const rootParts = normRoot.split("/").filter((part) => part.length > 0 && part !== ".");
    const targetParts = normalized.split("/").filter((part) => part.length > 0 && part !== ".");
    if (targetParts.length <= rootParts.length) return null;
    for (let i = 0; i < rootParts.length; i += 1) {
      const a = rootParts[i]!;
      const b = targetParts[i]!;
      if (isWindows ? a.toLowerCase() !== b.toLowerCase() : a !== b) return null;
    }
    relative = targetParts.slice(rootParts.length).join("/");
  }

  const segments: string[] = [];
  for (const part of relative.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") return null;
    segments.push(part);
  }
  return segments.length > 0 ? segments.join("/") : null;
}

/** Validates an already-decoded absolute media path (for host-verified thread blobs / scratch media). */
export function resolveSafeAbsoluteMediaPath(rawPath: string): string | null {
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed) || hasUnsafeScheme(trimmed)) return null;
  if (trimmed.startsWith("\\") || /^[\\/]{2}/.test(trimmed)) return null;
  const normalized = trimmed.replaceAll("\\", "/");
  if (normalized.split("/").includes("..")) return null;
  const root = normalized.startsWith("/") ? "/" : /^[a-zA-Z]:\//.exec(normalized)?.[0];
  if (!root) return null;
  const segments = normalized
    .slice(root.length)
    .split("/")
    .filter((part) => part.length > 0 && part !== ".");
  if (segments.length === 0) return null;
  const result = `${root}${segments.join("/")}`;
  return result.length <= MAX_ABSOLUTE_MEDIA_PATH_LENGTH ? result : null;
}

const inlineToolImageCacheByWire = new WeakMap<
  Goat2Wire,
  Map<string, ReadonlyArray<Goat2InlineToolOutputImageResult>>
>();

function inlineToolImageCacheKey(threadId: string, itemId: string): string {
  return JSON.stringify([threadId, itemId]);
}

function getWireInlineToolImageCache(
  wire: Goat2Wire,
): Map<string, ReadonlyArray<Goat2InlineToolOutputImageResult>> {
  let cache = inlineToolImageCacheByWire.get(wire);
  if (cache === undefined) {
    cache = new Map();
    inlineToolImageCacheByWire.set(wire, cache);
  }
  return cache;
}

function writeInlineToolImageCache(
  wire: Goat2Wire,
  key: string,
  entries: ReadonlyArray<Goat2InlineToolOutputImageResult>,
): void {
  const cache = getWireInlineToolImageCache(wire);
  cache.delete(key);
  cache.set(key, entries);
  if (cache.size > MAX_CACHED_INLINE_TOOL_IMAGE_ITEMS) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

function extractInlineToolImageEntries(
  output: unknown,
): ReadonlyArray<Goat2InlineToolOutputImageResult> {
  return toolOutputImageBlocks(output).map((block): Goat2InlineToolOutputImageResult => {
    const image = readToolOutputImage(block);
    if (!image?.data) return { status: "unavailable" };
    const compact = image.data.replace(/\s+/g, "");
    if (
      compact.length === 0 ||
      compact.length > MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH ||
      !BASE64_CHARS_RE.test(compact)
    ) {
      return { status: "unavailable" };
    }
    return {
      status: "inline",
      dataUrl: `data:${image.mimeType};base64,${compact}`,
      mimeType: image.mimeType,
    };
  });
}

function buildGetTurnItemCommand(threadId: string, itemId: string) {
  const scoped = decodeScopedTurnItemId(itemId);
  return scoped !== null
    ? ({
        type: "get_turn_item",
        threadId,
        itemId: scoped.itemId,
        runId: scoped.runId,
      } as const)
    : ({
        type: "get_turn_item",
        threadId,
        itemId,
      } as const);
}

function mapAssetError(resource: AssetResource, error: unknown): AssetAccessError {
  if (error instanceof Goat2CommandError) {
    if (error.code === "not_found") {
      if (resource._tag === "attachment") {
        return new AssetAttachmentNotFoundError({ resource });
      }
      return new AssetWorkspaceAssetNotFoundError({ resource });
    }
    if (error.reason === "outside_workspace" || error.reason === "workspace_path_outside_root") {
      return new AssetWorkspacePathValidationError({ resource, cause: error });
    }
    if (error.reason === "unsupported_media_type" || error.reason === "unsupported_preview_type") {
      return new AssetPreviewTypeValidationError({ resource });
    }
  }
  return new AssetWorkspaceAssetInspectionError({ resource, cause: error });
}

export function createGoat2AssetUrl(
  wire: Goat2Wire,
  input: AssetCreateUrlInput,
): Effect.Effect<AssetCreateUrlResult, AssetAccessError> {
  const { resource } = input;
  if (resource._tag === "attachment") {
    const threadId = getGoat2AttachmentThread(wire, resource.attachmentId);
    if (threadId === undefined) {
      return Effect.fail(new AssetAttachmentNotFoundError({ resource }));
    }
    return wire
      .command({
        type: "create_asset_url",
        threadId,
        attachmentId: resource.attachmentId,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetAttachmentNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            ...parseAssetUrlMetadata(asset),
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetAttachmentNotFoundError ? error : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "draft-workspace-file") {
    const relativePath = resolveSafeWorkspaceRelativePath(resource.path, resource.cwd);
    if (relativePath === null) {
      return Effect.fail(
        new AssetWorkspacePathValidationError({
          resource,
          cause: new Error("Workspace file path must be inside the workspace root."),
        }),
      );
    }
    return wire
      .command({
        type: "workspace_asset_url",
        cwd: resource.cwd,
        relativePath,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            sourcePath: relativePath,
            ...parseAssetUrlMetadata(asset),
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetWorkspaceAssetNotFoundError
            ? error
            : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "project-favicon") {
    return createGoat2ProjectLogoUrl(wire, resource);
  }

  if (resource._tag === "workspace-file" || resource._tag === "media-file") {
    const cwd = getGoat2ThreadCwd(wire, resource.threadId);
    if (cwd === undefined) {
      return Effect.fail(new AssetWorkspaceContextNotFoundError({ resource }));
    }
    const workspaceRelative = resolveSafeWorkspaceRelativePath(resource.path, cwd);
    const resolvedPath =
      workspaceRelative ??
      (resource._tag === "media-file" && !resource.hostOnly
        ? resolveSafeAbsoluteMediaPath(resource.path)
        : null);
    if (resolvedPath === null) {
      return Effect.fail(
        new AssetWorkspacePathValidationError({
          resource,
          cause: new Error("Workspace file path must be inside the workspace root."),
        }),
      );
    }
    return wire
      .command({
        type: "workspace_asset_url",
        cwd,
        relativePath: resolvedPath,
        threadId: resource.threadId,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            sourcePath: resolvedPath,
            ...parseAssetUrlMetadata(asset),
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetWorkspaceAssetNotFoundError
            ? error
            : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "tool-output-image") {
    return wire
      .command(buildGetTurnItemCommand(resource.threadId, resource.itemId))
      .pipe(
        Effect.flatMap((value) => {
          const item = value?.turnItem;
          const cacheKey = inlineToolImageCacheKey(resource.threadId, resource.itemId);
          if (!item || !isKnownTurnItem(item) || item.type !== "dynamic_tool" || item.outputOmitted === true) {
            writeInlineToolImageCache(wire, cacheKey, []);
            return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          }
          const blocks = toolOutputImageBlocks(item.output);
          const block = blocks[resource.index];
          const attachmentId =
            typeof block === "object" &&
            block !== null &&
            !Array.isArray(block) &&
            typeof (block as Record<string, unknown>)["attachmentId"] === "string"
              ? ((block as Record<string, unknown>)["attachmentId"] as string).trim()
              : "";
          if (!attachmentId) {
            writeInlineToolImageCache(wire, cacheKey, extractInlineToolImageEntries(item.output));
            return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          }
          return wire
            .command({
              type: "create_asset_url",
              threadId: resource.threadId,
              attachmentId,
            })
            .pipe(
              Effect.flatMap((minted) => {
                const asset = minted?.assetUrl;
                if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
                return Effect.succeed<AssetCreateUrlResult>({
                  relativeUrl: asset.relativeUrl,
                  expiresAt: asset.expiresAt,
                  ...parseAssetUrlMetadata(asset),
                });
              }),
            );
        }),
        Effect.mapError((error) =>
          error instanceof AssetWorkspaceAssetNotFoundError
            ? error
            : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "native-app-icon") {
    return wire
      .command({
        type: "native_app_icon_url",
        app: resource.app,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            ...parseAssetUrlMetadata(asset),
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetWorkspaceAssetNotFoundError
            ? error
            : mapAssetError(resource, error),
        ),
      );
  }

  return Effect.fail(new AssetPreviewTypeValidationError({ resource }));
}

export function createGoat2AttachmentUploadUrl(
  wire: Goat2Wire,
  input: AttachmentCreateUploadUrlInput,
): Effect.Effect<AttachmentCreateUploadUrlResult, AttachmentUploadSigningKeyError> {
  const attachment =
    input.type === "file"
      ? {
          type: "file" as const,
          name: input.name,
          mimeType: input.mimeType,
          sizeBytes: input.sizeBytes,
        }
      : {
          type: "image" as const,
          name: input.name,
          mimeType: input.mimeType as AttachmentImageMimeType,
          sizeBytes: input.sizeBytes,
        };
  return wire.command({ type: "create_attachment_upload_url", attachment }).pipe(
    Effect.flatMap((value) => {
      const upload = value?.attachmentUpload;
      if (!upload) {
        return Effect.fail(
          new AttachmentUploadSigningKeyError({
            cause: new Error("Host did not return attachment upload URL"),
          }),
        );
      }
      return Effect.succeed<AttachmentCreateUploadUrlResult>({
        attachmentId: upload.attachmentId,
        relativeUrl: upload.relativeUrl,
        expiresAt: upload.expiresAt,
      });
    }),
    Effect.mapError((error) =>
      error instanceof AttachmentUploadSigningKeyError
        ? error
        : new AttachmentUploadSigningKeyError({ cause: error }),
    ),
  );
}

export function deleteGoat2AttachmentUpload(
  wire: Goat2Wire,
  input: AttachmentDeleteInput,
) {
  return wire.command({ type: "delete_attachment_upload", attachmentId: input.attachmentId }).pipe(
    Effect.asVoid,
    Effect.mapError((error) => {
      if (
        error instanceof Goat2CommandError &&
        (error.reason === "attachment_not_found" || error.reason === "not_found")
      ) {
        return new AssetAttachmentNotFoundError({
          resource: { _tag: "attachment", attachmentId: input.attachmentId },
        });
      }
      return error;
    }),
  );
}

export function resolveGoat2InlineToolOutputImage(
  wire: Goat2Wire,
  input: Goat2InlineToolOutputImageInput,
): Effect.Effect<Goat2InlineToolOutputImageResult, never> {
  if (!Number.isInteger(input.index) || input.index < 0) {
    return Effect.succeed({ status: "unavailable" });
  }
  const cacheKey = inlineToolImageCacheKey(input.threadId, input.itemId);
  const cached = getWireInlineToolImageCache(wire).get(cacheKey);
  if (cached !== undefined) {
    return Effect.succeed(cached[input.index] ?? { status: "unavailable" });
  }
  return wire.command(buildGetTurnItemCommand(input.threadId, input.itemId)).pipe(
    Effect.map((value): Goat2InlineToolOutputImageResult => {
      const item = value?.turnItem;
      if (!item || !isKnownTurnItem(item) || item.type !== "dynamic_tool" || item.outputOmitted === true) {
        writeInlineToolImageCache(wire, cacheKey, []);
        return { status: "unavailable" };
      }
      const entries = extractInlineToolImageEntries(item.output);
      writeInlineToolImageCache(wire, cacheKey, entries);
      return entries[input.index] ?? { status: "unavailable" };
    }),
    Effect.catch(() => Effect.succeed<Goat2InlineToolOutputImageResult>({ status: "error" })),
  );
}

export function resolveGoat2SurfaceIconUrl(
  wire: Goat2Wire,
  input: Goat2SurfaceIconUrlInput,
): Effect.Effect<Goat2SurfaceIconUrlResult, never> {
  if (!/^[0-9a-f]{64}$/u.test(input.iconHash)) {
    return Effect.succeed<Goat2SurfaceIconUrlResult>({ status: "unavailable" });
  }
  return wire
    .command({ type: "surface_icon_url", iconHash: input.iconHash })
    .pipe(
      Effect.map((value): Goat2SurfaceIconUrlResult => {
        const asset = value?.assetUrl;
        if (!asset || typeof asset.relativeUrl !== "string" || typeof asset.expiresAt !== "number") {
          return { status: "unavailable" };
        }
        return { status: "ok", relativeUrl: asset.relativeUrl, expiresAt: asset.expiresAt };
      }),
      Effect.catch(() => Effect.succeed<Goat2SurfaceIconUrlResult>({ status: "unavailable" })),
    );
}

type ProjectFaviconResource = Extract<AssetResource, { readonly _tag: "project-favicon" }>;

/**
 * A project's repository logo (GOAT 2 project logo, owner 2026-12-11): the project's own `faviconPath` when it has one,
 * otherwise the first standard logo file findProjectLogoPath finds through `workspace_list_entries`, minted with
 * `workspace_asset_url`. Both host commands keep every path inside the workspace and out of its secrets, and the host
 * serves SVG under a locked CSP to an <img>. No logo is a not-found error, so the client draws its folder icon.
 */
function createGoat2ProjectLogoUrl(
  wire: Goat2Wire,
  resource: ProjectFaviconResource,
): Effect.Effect<AssetCreateUrlResult, AssetAccessError> {
  const cwd = resource.cwd;
  const listFolder = (directoryPath: string) =>
    Effect.runPromise(
      wire.command({ type: "workspace_list_entries", cwd, directoryPath }).pipe(
        Effect.map((value) => {
          const entries = (value as { readonly workspaceListing?: { readonly entries?: unknown } } | undefined)
            ?.workspaceListing?.entries;
          return Array.isArray(entries) ? (entries as ReadonlyArray<ProjectLogoEntry>) : null;
        }),
        Effect.catch(() => Effect.succeed(null)),
      ),
    );
  const explicit = resource.path ? resolveSafeWorkspaceRelativePath(resource.path, cwd) : null;
  const located: Effect.Effect<string | null> =
    explicit !== null ? Effect.succeed(explicit) : Effect.promise(() => findProjectLogoPath(listFolder));
  return located.pipe(
    Effect.flatMap((relativePath) => {
      if (relativePath === null) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
      return wire.command({ type: "workspace_asset_url", cwd, relativePath }).pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            sourcePath: relativePath,
            ...parseAssetUrlMetadata(asset),
          });
        }),
      );
    }),
    Effect.mapError((error) =>
      error instanceof AssetWorkspaceAssetNotFoundError ? error : mapAssetError(resource, error),
    ),
  );
}

export const registerGoat2MediaMethods = () => ({
  [WS_METHODS.assetsCreateUrl]: (wire: Goat2Wire, input: unknown) =>
    createGoat2AssetUrl(wire, input as AssetCreateUrlInput),
  [WS_METHODS.attachmentsCreateUploadUrl]: (wire: Goat2Wire, input: unknown) =>
    createGoat2AttachmentUploadUrl(wire, input as AttachmentCreateUploadUrlInput),
  [WS_METHODS.attachmentsDelete]: (wire: Goat2Wire, input: unknown) =>
    deleteGoat2AttachmentUpload(wire, input as AttachmentDeleteInput),
  [GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD]: (wire: Goat2Wire, input: unknown) =>
    resolveGoat2InlineToolOutputImage(wire, input as Goat2InlineToolOutputImageInput),
  [GOAT2_SURFACE_ICON_URL_METHOD]: (wire: Goat2Wire, input: unknown) =>
    resolveGoat2SurfaceIconUrl(wire, input as Goat2SurfaceIconUrlInput),
});
