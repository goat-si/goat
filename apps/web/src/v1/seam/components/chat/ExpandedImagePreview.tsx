import { webT } from "../../../../i18n/index.ts";
// Seam (lane F / Wave 2C): replaces v1 apps/web/src/components/chat/ExpandedImagePreview.tsx @916b5cc.
// Builds sanitized lightbox previews for markdown media, workspace images, and attachments.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type {
  AssetCreateUrlResult,
  AssetResource,
  EnvironmentId,
  ScopedThreadRef,
  SnapShotSource,
} from "@goat2/contracts";
import {
  resolveMediaSource,
  type ResolveMediaSourceInput,
} from "@goat2/client-runtime/media-source";
import { squashAtomCommandFailure, type AtomCommandResult } from "@goat2/client-runtime/state/runtime";
import { videoMimeType } from "../../goat2/composer/videoMime";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import type { MediaActionSource } from "../media/MediaActions.ts";
import type { ChatFileAttachment, ChatImageAttachment } from "../../../types.ts";
import { isVideoAttachment } from "../../../types.ts";

export interface ExpandedImageItem {
  src: string | null;
  name: string;
  mimeType?: string;
  type?: "video";
  /** Revoke this owned object URL; other blob URLs belong to the timeline. */
  ownsSrc?: boolean;
  source?: SnapShotSource;
  onCopySnapshot?: () => Promise<void>;
  autoPlay?: boolean;
  originalUrl?: string;
  srcFragment?: string;
  actionsSource?: MediaActionSource;
}

export interface ExpandedImageLabels {
  readonly dialogAria?: string | undefined;
  readonly previousAria?: string | undefined;
  readonly nextAria?: string | undefined;
  readonly counterKind?: "screen-cell" | undefined;
}

export interface ExpandedImagePreview {
  images: ExpandedImageItem[];
  index: number;
  readonly threadId?: string | undefined;
  readonly labels?: ExpandedImageLabels | undefined;
}

export function expandedImageKey(preview: ExpandedImagePreview): string {
  const item = preview.images[preview.index];
  const asset = item?.actionsSource?.asset;
  return `${item?.src ?? (asset ? JSON.stringify([asset.environmentId, asset.resource]) : "image")}:${preview.index}`;
}

export async function resolveMarkdownMediaPreview(input: {
  readonly source?: string;
  readonly resolvedFilePath?: string | undefined;
  readonly cwd?: string | undefined;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly httpBaseUrl?: string | undefined;
  readonly environmentConnection?: ResolveMediaSourceInput["environmentConnection"];
  readonly onOpenFile?: ((path: string) => void) | undefined;
  readonly createAssetUrl?: (input: {
    readonly environmentId: EnvironmentId;
    readonly input: { readonly resource: AssetResource };
  }) => Promise<AtomCommandResult<AssetCreateUrlResult, unknown>>;
  readonly [key: string]: unknown;
}): Promise<ExpandedImagePreview | null> {
  if (typeof input.source !== "string" || !input.source.trim()) return null;
  const media = resolveMediaSource(input.source, {
    threadId: input.threadRef?.threadId,
    workspaceRoot: input.cwd,
    resolvedFilePath: input.resolvedFilePath,
    environmentConnection: input.environmentConnection,
  });
  if (media === null) return null;
  const { kind, name, reference } = media;
  const panelPath = reference?.kind === "file" ? (reference.relativePath ?? reference.path) : undefined;

  let src: string | null = null;
  let asset: MediaActionSource["asset"];
  if (media.access === "direct") {
    src = sanitizeMediaUrl(media.uri, kind);
    if (!src) return null;
  } else {
    if (media.access === "unavailable") {
      if (media.reason) throw new Error(media.reason);
      return null;
    }
    if (!input.threadRef || !input.createAssetUrl) return null;
    asset = { environmentId: input.threadRef.environmentId, resource: media.resource };
    const result = await input.createAssetUrl({
      environmentId: asset.environmentId,
      input: { resource: asset.resource },
    });
    if (result._tag === "Failure") throw squashAtomCommandFailure(result);
    src = sanitizeMediaUrl(result.value.relativeUrl + media.srcFragment, kind);
    if (!src) throw new Error(webT("chat.mediaUrlInvalid"));
  }

  return {
    images: [
      {
        src,
        name,
        ...(kind === "video" ? { type: "video" as const, autoPlay: false } : {}),
        ...(media.access === "direct" ? { originalUrl: src } : {}),
        ...(media.srcFragment ? { srcFragment: media.srcFragment } : {}),
        actionsSource: {
          kind,
          name,
          src,
          ...(reference ? { reference } : {}),
          ...(asset ? { asset } : {}),
          ...(panelPath && input.onOpenFile ? { onOpenFile: () => input.onOpenFile?.(panelPath) } : {}),
        },
      },
    ],
    index: 0,
  };
}

export function buildExpandedImagePreview(
  images: ReadonlyArray<ChatImageAttachment | { readonly id: string; readonly type: string; readonly name: string; readonly mimeType?: string; readonly previewUrl?: string; readonly file?: File; readonly source?: SnapShotSource }>,
  selectedImageId: string,
  onCopySnapshot?: (id: string) => Promise<void>,
): ExpandedImagePreview | null {
  const selected = images.find((image) => image.id === selectedImageId);
  if (selected?.type === "file" && "file" in selected && selected.file && isVideoAttachment(selected as unknown as ChatFileAttachment)) {
    return {
      images: [
        {
          src: URL.createObjectURL(selected.file),
          name: selected.name,
          type: "video",
          ownsSrc: true,
        },
      ],
      index: 0,
    };
  }
  const previewable = images.flatMap((image) => {
    const safe = image.type === "image" ? sanitizeMediaUrl(image.previewUrl, "image") : null;
    if (!safe) return [];
    return [{ id: image.id, src: safe, name: image.name, mimeType: image.mimeType, source: image.source }];
  });
  if (previewable.length === 0) return null;
  const selectedIndex = previewable.findIndex((image) => image.id === selectedImageId);
  if (selectedIndex < 0) return null;
  return {
    images: previewable.map((image) => ({
      src: image.src,
      name: image.name,
      ...(image.mimeType ? { mimeType: image.mimeType } : {}),
      ...(image.source?.kind === "snap-shot"
        ? {
            source: image.source,
            ...(onCopySnapshot ? { onCopySnapshot: () => onCopySnapshot(image.id) } : {}),
          }
        : {}),
    })),
    index: selectedIndex,
  };
}

export function buildAttachmentVideoPreview(
  environmentId: EnvironmentId,
  attachment: ChatFileAttachment,
): ExpandedImagePreview | null {
  if (!isVideoAttachment(attachment)) return null;
  const src = sanitizeMediaUrl(attachment.previewUrl ?? null, "video");
  const asset: MediaActionSource["asset"] | undefined =
    attachment.downloadable === false
      ? undefined
      : {
          environmentId,
          resource: {
            _tag: "attachment" as const,
            attachmentId: attachment.id,
            fileName: attachment.name,
            mimeType: videoMimeType(attachment) ?? attachment.mimeType,
          },
        };
  if (src === null && asset === undefined) return null;
  return {
    images: [
      {
        src,
        name: attachment.name,
        type: "video",
        actionsSource: {
          kind: "video",
          name: attachment.name,
          src,
          ...(asset ? { asset } : {}),
        },
      },
    ],
    index: 0,
  };
}
