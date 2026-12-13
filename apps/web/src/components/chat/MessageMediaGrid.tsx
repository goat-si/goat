// Seam (goat2_chat_media_parity S2): T3-quality inline image/video collage and standalone
// natural-aspect-ratio attachment renderer for both user and assistant message rows.
// Renders standalone images at natural aspect ratio (never squished to a 2-col 100px box),
// 2/3/4+ multi-media collages, sized shimmer placeholders while minting, clear error+Retry
// placeholders on failure, MediaActions right-click menus, and rich ExpandedImageDialog galleries.
import { useState } from "react";
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { useWebT } from "../../i18n/index.ts";
import { RotateCwIcon, TriangleAlertIcon } from "../solar";
import { MediaActions, type MediaActionSource } from "../media/MediaActions.tsx";
import { cn } from "../../lib/utils";
import type { ChatFileAttachment, ChatImageAttachment } from "../../types.ts";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { sanitizeMediaUrl } from "../../timeline/assetUrl.ts";
import { AttachmentImage } from "../media/AttachmentImage.tsx";
import type { ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import {
  SNAP_SHOT_ATTACHMENT_FRAME_CLASS,
  SnapShotAttachmentDetails,
} from "./SnapShotAttachmentDetails.tsx";
import { UserVideoAttachment } from "./UserVideoAttachment.tsx";

function attachmentImageResource(image: ChatImageAttachment): AssetResource {
  return {
    _tag: "attachment",
    attachmentId: image.id,
    fileName: image.name,
    mimeType: image.mimeType,
  };
}

function buildMessageGalleryPreview(
  environmentId: EnvironmentId,
  images: ReadonlyArray<ChatImageAttachment>,
  selectedId: string,
  resolvedUrls: ReadonlyMap<string, string>,
  copySnapshot?: (id: string) => Promise<void>,
): ExpandedImagePreview | null {
  const items: Array<{ readonly id: string; readonly item: ExpandedImageItem }> = [];
  for (const image of images) {
    const rawSrc = resolvedUrls.get(image.id) ?? image.previewUrl ?? null;
    const safeSrc = sanitizeMediaUrl(rawSrc, "image");
    const resource = attachmentImageResource(image);
    const actionsSource: MediaActionSource = {
      kind: "image",
      name: image.name,
      src: safeSrc,
      asset: { environmentId, resource },
    };
    items.push({
      id: image.id,
      item: {
        src: safeSrc,
        name: image.name,
        mimeType: image.mimeType,
        actionsSource,
        ...(image.source?.kind === "snap-shot"
          ? {
              source: image.source,
              ...(copySnapshot ? { onCopySnapshot: () => copySnapshot(image.id) } : {}),
            }
          : {}),
      },
    });
  }
  if (items.length === 0) return null;
  const index = items.findIndex((entry) => entry.id === selectedId);
  if (index < 0) return null;
  return {
    images: items.map((entry) => entry.item),
    index,
  };
}

function MessageImageTile(props: {
  readonly environmentId: EnvironmentId;
  readonly image: ChatImageAttachment;
  readonly standalone: boolean;
  readonly fillCell?: boolean;
  readonly spanTwoRows?: boolean;
  readonly copySnapshot?: ((id: string) => Promise<void>) | undefined;
  readonly onOpen: (resolvedSrc: string | null) => void;
}) {
  const t = useWebT();
  const { image, environmentId, standalone, fillCell, spanTwoRows } = props;
  const resource = attachmentImageResource(image);
  const assetState = useAssetUrlState(environmentId, resource);
  const refreshAsset = useAssetUrlRefresh(environmentId, resource);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);

  const rawSrc = assetState._tag === "Success" ? assetState.url : (image.previewUrl ?? null);
  const safeSrc = sanitizeMediaUrl(rawSrc, "image");
  const isSnapShot = image.source?.kind === "snap-shot";
  const isLoading =
    resource !== null && assetState._tag === "Loading" && safeSrc === null && !retrying;
  const loadFailed =
    !isLoading &&
    (safeSrc === null || failedSrc === safeSrc || (assetState._tag === "Failure" && !image.previewUrl));

  const knownDims = assetState._tag === "Success" ? assetState.imageDimensions : undefined;
  const standaloneAspectStyle =
    standalone && !isSnapShot && knownDims
      ? { aspectRatio: `${knownDims.width} / ${knownDims.height}` }
      : undefined;

  const actionsSource: MediaActionSource = {
    kind: "image",
    name: image.name,
    src: safeSrc,
    ...(resource ? { asset: { environmentId, resource } } : {}),
  };

  const handleRetry = () => {
    if (retrying) return;
    setRetrying(true);
    void (resource ? refreshAsset() : Promise.resolve(safeSrc))
      .then((nextUrl) => {
        if (nextUrl || !resource) {
          setFailedSrc(null);
          setLoadAttempt((n) => n + 1);
        }
      })
      .finally(() => setRetrying(false));
  };

  const frameClass = isSnapShot
    ? cn(SNAP_SHOT_ATTACHMENT_FRAME_CLASS, "col-span-2 bg-background/70")
    : standalone
      ? "relative inline-flex max-w-full overflow-hidden rounded-lg border border-border/80 bg-background/70"
      : cn(
          "relative min-h-0 overflow-hidden rounded-lg border border-border/80 bg-background/70",
          spanTwoRows ? "row-span-2 h-full" : fillCell ? "h-full" : "aspect-[4/3]",
        );

  if (isLoading) {
    return (
      <div
        data-message-image-tile={image.id}
        data-image-state="loading"
        role="status"
        aria-label={t("chat.loadingImage")}
        className={cn(
          frameClass,
          standalone && !isSnapShot && "aspect-[4/3] w-56 max-w-full",
          "items-center justify-center bg-muted/50 animate-pulse",
        )}
        style={standaloneAspectStyle}
      />
    );
  }

  if (loadFailed || retrying || !safeSrc) {
    return (
      <div
        data-message-image-tile={image.id}
        data-image-state="unavailable"
        role="alert"
        className={cn(
          frameClass,
          standalone && !isSnapShot && "min-h-28 w-56 max-w-full",
          "flex flex-col items-center justify-center gap-1.5 bg-muted/40 px-3 py-3 text-center text-2xs text-muted-foreground",
        )}
      >
        <TriangleAlertIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
        <span className="max-w-full truncate font-medium text-foreground/80">{image.name}</span>
        <span>{t("chat.mediaImageUnavailable")}</span>
        {resource !== null || failedSrc !== null ? (
          <button
            type="button"
            disabled={retrying}
            onClick={handleRetry}
            className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border/70 bg-background px-2 py-0.5 text-2xs font-medium text-foreground transition-colors hover:bg-muted disabled:opacity-50"
          >
            <RotateCwIcon aria-hidden="true" className="size-3" />
            <span>{t(retrying ? "search.retrying" : "status.action.retry")}</span>
          </button>
        ) : null}
      </div>
    );
  }

  return (
    <div
      data-message-image-tile={image.id}
      data-image-state="ready"
      className={frameClass}
      style={standaloneAspectStyle}
    >
      <MediaActions source={actionsSource}>
        <button
          type="button"
          className={cn(
            "block cursor-zoom-in focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
            standalone && !isSnapShot ? "max-w-full" : "size-full",
          )}
          aria-label={t("composer.preview", { label: image.name })}
          onClick={() => props.onOpen(safeSrc)}
        >
          <AttachmentImage
            key={loadAttempt}
            name={image.name}
            mimeType={image.mimeType}
            src={safeSrc}
            alt={image.name}
            decoding="async"
            loading="lazy"
            draggable={false}
            onError={() => setFailedSrc(safeSrc)}
            className={cn(
              "block",
              standalone && !isSnapShot
                ? "max-h-60 min-h-20 w-auto min-w-24 max-w-full object-contain"
                : "size-full object-cover",
            )}
          />
        </button>
      </MediaActions>
      {image.source?.kind === "snap-shot" ? (
        <SnapShotAttachmentDetails
          source={image.source}
          onCopySnapshot={
            props.copySnapshot
              ? () => props.copySnapshot?.(image.id) ?? Promise.resolve()
              : undefined
          }
        />
      ) : null}
    </div>
  );
}

export function MessageMediaGrid(props: {
  readonly environmentId: EnvironmentId;
  readonly images: ReadonlyArray<ChatImageAttachment>;
  readonly videos: ReadonlyArray<ChatFileAttachment>;
  readonly onImageExpand: (preview: ExpandedImagePreview) => void;
  readonly copySnapshot?: ((id: string) => Promise<void>) | undefined;
  readonly className?: string | undefined;
}) {
  const { environmentId, images, videos, onImageExpand, copySnapshot } = props;
  if (images.length === 0 && videos.length === 0) return null;

  const hasSnapShot = images.some((image) => image.source?.kind === "snap-shot");
  const isSingleStandaloneImage = images.length === 1 && videos.length === 0 && !hasSnapShot;
  const isThreeImageCollage = images.length === 3 && videos.length === 0 && !hasSnapShot;
  const isVideoOnly = images.length === 0 && videos.length > 0;

  const openImage = (clickedId: string, resolvedSrc: string | null) => {
    const resolved = new Map<string, string>();
    if (resolvedSrc) resolved.set(clickedId, resolvedSrc);
    const preview = buildMessageGalleryPreview(
      environmentId,
      images,
      clickedId,
      resolved,
      copySnapshot,
    );
    if (preview) onImageExpand(preview);
  };

  if (isSingleStandaloneImage) {
    const single = images[0];
    if (!single) return null;
    return (
      <div
        data-message-media-grid="single"
        data-turn-media-gallery=""
        className={cn("mb-2 flex max-w-full", props.className)}
      >
        <MessageImageTile
          environmentId={environmentId}
          image={single}
          standalone
          copySnapshot={copySnapshot}
          onOpen={(src) => openImage(single.id, src)}
        />
      </div>
    );
  }

  if (isVideoOnly) {
    return (
      <div
        data-message-media-grid="video"
        className={cn("mb-2 flex w-full max-w-[24rem] flex-col gap-2", props.className)}
      >
        {videos.map((file) => (
          <UserVideoAttachment key={file.id} file={file} />
        ))}
      </div>
    );
  }

  return (
    <div
      data-message-media-grid={isThreeImageCollage ? "collage-3" : "grid"}
      data-turn-media-gallery=""
      className={cn(
        "mb-2 grid w-full max-w-[20rem] gap-1.5",
        isThreeImageCollage ? "h-52 grid-cols-[3fr_2fr] grid-rows-2" : "grid-cols-2",
        props.className,
      )}
    >
      {images.map((image, index) => (
        <MessageImageTile
          key={image.id}
          environmentId={environmentId}
          image={image}
          standalone={false}
          fillCell={isThreeImageCollage}
          spanTwoRows={isThreeImageCollage && index === 0}
          copySnapshot={copySnapshot}
          onOpen={(src) => openImage(image.id, src)}
        />
      ))}
      {videos.map((file) => (
        <div key={file.id} className="col-span-2">
          <UserVideoAttachment file={file} />
        </div>
      ))}
    </div>
  );
}
