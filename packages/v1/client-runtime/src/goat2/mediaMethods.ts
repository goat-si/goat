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
  type AssetResource,
  type AttachmentCreateUploadUrlInput,
  type AttachmentCreateUploadUrlResult,
} from "@goat/contracts";
import { isKnownTurnItem, type AttachmentImageMimeType } from "@goat2/contracts-rs";
import {
  MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH,
  readToolOutputImage,
  toolOutputImageBlocks,
} from "@goat/shared/toolOutput";
import * as Effect from "effect/Effect";
import { decodeScopedTurnItemId } from "./threadProjection.ts";
import {
  getGoat2AttachmentThread,
  getGoat2ThreadCwd,
  type Goat2Wire,
} from "./threadRegistry.ts";
import { Goat2CommandError } from "./wire.ts";

export const GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD = "goat2.inlineToolOutputImage" as const;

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
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetAttachmentNotFoundError ? error : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "draft-workspace-file") {
    return wire
      .command({
        type: "workspace_asset_url",
        cwd: resource.cwd,
        relativePath: resource.path,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            sourcePath: resource.path,
          });
        }),
        Effect.mapError((error) =>
          error instanceof AssetWorkspaceAssetNotFoundError
            ? error
            : mapAssetError(resource, error),
        ),
      );
  }

  if (resource._tag === "workspace-file" || resource._tag === "media-file") {
    const cwd = getGoat2ThreadCwd(wire, resource.threadId);
    if (cwd === undefined) {
      return Effect.fail(new AssetWorkspaceContextNotFoundError({ resource }));
    }
    return wire
      .command({
        type: "workspace_asset_url",
        cwd,
        relativePath: resource.path,
        threadId: resource.threadId,
      })
      .pipe(
        Effect.flatMap((value) => {
          const asset = value?.assetUrl;
          if (!asset) return Effect.fail(new AssetWorkspaceAssetNotFoundError({ resource }));
          return Effect.succeed<AssetCreateUrlResult>({
            relativeUrl: asset.relativeUrl,
            expiresAt: asset.expiresAt,
            sourcePath: resource.path,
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

export const registerGoat2MediaMethods = () => ({
  [WS_METHODS.assetsCreateUrl]: (wire: Goat2Wire, input: unknown) =>
    createGoat2AssetUrl(wire, input as AssetCreateUrlInput),
  [WS_METHODS.attachmentsCreateUploadUrl]: (wire: Goat2Wire, input: unknown) =>
    createGoat2AttachmentUploadUrl(wire, input as AttachmentCreateUploadUrlInput),
  [GOAT2_INLINE_TOOL_OUTPUT_IMAGE_METHOD]: (wire: Goat2Wire, input: unknown) =>
    resolveGoat2InlineToolOutputImage(wire, input as Goat2InlineToolOutputImageInput),
});
