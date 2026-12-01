// Composer attachment preview strip (P5-U2 S24): image thumbnails + file rows above the editor.
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerAttachmentStrip.tsx (:110-308 image row, :406-500 file list).
import { useState } from "react";
import { formatAttachmentSize } from "@goat/client-runtime/state/attachments";
import { CircleAlertIcon, XIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { RefreshIcon } from "../../../components/ui/refresh-icon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { PierreEntryIcon } from "../../../components/chat/PierreEntryIcon";
import { formatAttachmentUploadProgress } from "../../../lib/attachmentUploadState";
import { ExpandedImageDialog } from "../../components/chat/ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "../../components/chat/ExpandedImagePreview.tsx";
import { useTheme } from "../../hooks/useTheme";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";

export function ComposerAttachmentStrip(props: {
  readonly items: ReadonlyArray<ComposerUploadItem>;
  readonly onRemove: (id: string) => void;
  readonly onRetry?: ((id: string) => void) | undefined;
}) {
  const { items, onRemove, onRetry } = props;
  const { resolvedTheme } = useTheme();
  const [expandedPreview, setExpandedPreview] = useState<ExpandedImagePreview | null>(null);

  if (items.length === 0) return null;

  const images = items.filter((item) => item.type === "image");
  const files = items.filter((item) => item.type === "file");
  const failedImageReason = images.find((item) => item.status === "failed" && item.reason)?.reason ?? null;

  const openImagePreview = (clickedId: string) => {
    const previewable = images
      .map((item) => ({ item, safeSrc: sanitizeMediaUrl(item.previewUrl, "image") }))
      .filter((entry): entry is { item: ComposerUploadItem; safeSrc: string } => entry.safeSrc !== null);
    const index = previewable.findIndex(({ item }) => item.id === clickedId);
    if (index < 0) return;
    setExpandedPreview({
      images: previewable.map(({ item, safeSrc }) => ({
        key: item.id,
        name: item.name,
        src: safeSrc,
        ownsSrc: false,
      })),
      index,
    });
  };

  return (
    <div data-composer-attachments="true">
      {images.length > 0 ? (
        <div
          data-composer-attachment-images="true"
          className="mb-3 flex max-w-full flex-wrap gap-2"
        >
          {images.map((image) => {
            const safePreviewUrl = sanitizeMediaUrl(image.previewUrl, "image");
            return (
            <div
              key={image.id}
              data-composer-attachment={image.id}
              data-attachment-type="image"
              data-attachment-status={image.status}
              className="group/attachment relative h-16 w-16 shrink-0 overflow-hidden rounded-lg border border-border/80 bg-background"
            >
              {safePreviewUrl ? (
                <button
                  type="button"
                  className="h-full w-full cursor-zoom-in"
                  aria-label={`Preview ${image.name}`}
                  onClick={() => openImagePreview(image.id)}
                >
                  <img
                    src={safePreviewUrl}
                    alt={image.name}
                    className="h-full w-full object-cover"
                  />
                </button>
              ) : (
                <div className="flex h-full w-full items-center justify-center px-1 text-center text-3xs text-secondary-label">
                  {image.name}
                </div>
              )}
              {image.status === "uploading" ? (
                <span className="pointer-events-none absolute inset-x-0 bottom-0 bg-background/85 px-1 text-center text-3xs text-foreground">
                  {formatAttachmentUploadProgress(image.progress ?? 0)}
                </span>
              ) : null}
              {image.status === "failed" && image.retryable && onRetry ? (
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <Button
                        variant="overlay"
                        size="icon-xs"
                        className="absolute bottom-1 left-1"
                        onClick={() => onRetry(image.id)}
                        aria-label={`Retry upload for ${image.name}`}
                      />
                    }
                  >
                    <RefreshIcon />
                  </TooltipTrigger>
                  <TooltipPopup side="top">{image.reason ?? "Upload failed"}</TooltipPopup>
                </Tooltip>
              ) : image.status === "failed" ? (
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <span
                        role="img"
                        aria-label={image.reason ?? "Attachment failed"}
                        className="absolute bottom-1 left-1 inline-flex items-center justify-center rounded bg-background/85 p-0.5 text-destructive"
                      >
                        <CircleAlertIcon className="size-3" />
                      </span>
                    }
                  />
                  <TooltipPopup side="top">{image.reason ?? "Attachment failed"}</TooltipPopup>
                </Tooltip>
              ) : null}
              <Button
                variant="media-close"
                size="icon-xs"
                className="absolute right-1 top-1"
                onClick={() => onRemove(image.id)}
                aria-label={`Remove ${image.name}`}
              >
                <XIcon />
              </Button>
            </div>
            );
          })}
        </div>
      ) : null}
      {failedImageReason ? (
        <p role="alert" data-composer-attachment-error="true" className="mb-2 text-xs text-destructive">
          {failedImageReason}
        </p>
      ) : null}
      {files.length > 0 ? (
        <div data-composer-attachment-files="true" className="mb-3 flex flex-col gap-1">
          {files.map((file) => (
            <div
              key={file.id}
              data-composer-attachment={file.id}
              data-attachment-type="file"
              data-attachment-status={file.status}
              className="flex min-w-0 items-center gap-2 py-1 text-sm text-foreground"
            >
              <PierreEntryIcon
                pathValue={file.name}
                kind="file"
                mimeType={file.mimeType}
                theme={resolvedTheme}
              />
              <span className="min-w-0 flex-1 truncate text-left">{file.name}</span>
              <span
                className={
                  file.status === "failed"
                    ? "shrink-0 text-xs text-destructive"
                    : "shrink-0 text-xs text-secondary-label"
                }
              >
                {file.status === "uploading"
                  ? formatAttachmentUploadProgress(file.progress ?? 0)
                  : file.status === "failed"
                    ? (file.reason ?? "Upload failed")
                    : formatAttachmentSize(file.sizeBytes)}
              </span>
              {file.status === "failed" && file.retryable && onRetry ? (
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        onClick={() => onRetry(file.id)}
                        aria-label={`Retry upload for ${file.name}`}
                      />
                    }
                  >
                    <RefreshIcon />
                  </TooltipTrigger>
                  <TooltipPopup side="top">{file.reason ?? "Upload failed"}</TooltipPopup>
                </Tooltip>
              ) : null}
              <Button
                variant="ghost"
                size="icon-xs"
                onClick={() => onRemove(file.id)}
                aria-label={`Remove ${file.name}`}
              >
                <XIcon />
              </Button>
            </div>
          ))}
        </div>
      ) : null}
      <ExpandedImageDialog preview={expandedPreview} onClose={() => setExpandedPreview(null)} />
    </div>
  );
}
