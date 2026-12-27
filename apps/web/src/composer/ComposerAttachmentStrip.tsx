import { useWebT } from "../i18n/index.ts";
// Composer attachment preview strip (P5-U2 S24): image thumbnails + file rows above the editor.
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerAttachmentStrip.tsx (:110-308 image row, :406-500 file list).
import { useState } from "react";
import {
  classifyAudioDelivery,
  classifyVideoDelivery,
  type AudioInputCapabilitiesLike,
  type VideoInputCapabilitiesLike,
} from "@goat2/client";
import { audioMimeType } from "@goat2/client/audio-mime";
import { formatAttachmentSize } from "~/lib/attachmentUpload.ts";
import { videoMimeType } from "@goat2/client/video-mime";
import { CircleAlertIcon, PlayIcon, TextIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../components/ui/popover";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { PierreEntryIcon } from "../components/chat/PierreEntryIcon";
import { formatAttachmentUploadProgress } from "../lib/attachmentUploadState";
import { prepareVideoFirstFrame } from "../lib/videoFirstFrame";
import { ExpandedImageDialog } from "../deferredExpandedImageDialog.ts";
import type { ExpandedImagePreview } from "../components/chat/ExpandedImagePreview.tsx";
import { useTheme } from "../hooks/useTheme";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";

export function ComposerAttachmentStrip(props: {
  readonly items: ReadonlyArray<ComposerUploadItem>;
  readonly onRemove: (id: string) => void;
  readonly onRetry?: ((id: string) => void) | undefined;
  readonly videoInput?: VideoInputCapabilitiesLike | null | undefined;
  readonly showVideoDeliveryHint?: boolean | undefined;
  readonly audioInput?: AudioInputCapabilitiesLike | null | undefined;
  readonly showAudioDeliveryHint?: boolean | undefined;
}) {
  const t = useWebT();
  const { items, onRemove, onRetry, videoInput, showVideoDeliveryHint, audioInput, showAudioDeliveryHint } = props;
  const { resolvedTheme } = useTheme();
  const [expandedPreview, setExpandedPreview] = useState<ExpandedImagePreview | null>(null);

  if (items.length === 0) return null;

  const images = items.filter((item) => item.type === "image");
  const videos = items.filter((item) => item.type === "file" && videoMimeType(item) !== null);
  const files = items.filter((item) => item.type === "file" && videoMimeType(item) === null);
  const failedMediaReason =
    [...images, ...videos].find((item) => item.status === "failed" && item.reason)?.reason ?? null;

  const openImagePreview = (clickedId: string) => {
    const previewable = images
      .map((item) => ({ item, safeSrc: sanitizeMediaUrl(item.previewUrl, "image") }))
      .filter((entry): entry is { item: ComposerUploadItem; safeSrc: string } => entry.safeSrc !== null);
    const index = previewable.findIndex(({ item }) => item.id === clickedId);
    if (index < 0) return;
    setExpandedPreview({
      images: previewable.map(({ item, safeSrc }) => ({
        name: item.name,
        mimeType: item.mimeType,
        src: safeSrc,
        ownsSrc: false,
      })),
      index,
    });
  };

  const openVideoPreview = (video: ComposerUploadItem) => {
    const safeSrc = sanitizeMediaUrl(video.previewUrl, "video");
    if (!safeSrc) return;
    setExpandedPreview({
      images: [
        {
          name: video.name,
          mimeType: video.mimeType,
          type: "video",
          src: safeSrc,
          ownsSrc: false,
          autoPlay: true,
        },
      ],
      index: 0,
    });
  };

  return (
    <div data-composer-attachments="true">
      {images.length > 0 || videos.length > 0 ? (
        <div
          data-composer-attachment-images="true"
          className="mb-3 flex max-w-full flex-wrap gap-2"
        >
          {images.map((image) => {
            const safePreviewUrl = sanitizeMediaUrl(image.previewUrl, "image");
            const snapShotContext = image.snapShotContext;
            const snapShotLabel =
              snapShotContext?.appName?.trim() ||
              snapShotContext?.windowTitle?.trim() ||
              null;
            return (
            <div
              key={image.id}
              data-composer-attachment={image.id}
              data-attachment-type="image"
              data-attachment-status={image.status}
              data-snapshot-attachment={snapShotContext ? "true" : undefined}
              className={
                snapShotContext
                  ? "group/attachment relative h-16 w-36 shrink-0 overflow-hidden rounded-lg border border-border/80 bg-background"
                  : "group/attachment relative h-16 w-16 shrink-0 overflow-hidden rounded-lg border border-border/80 bg-background"
              }
            >
              {safePreviewUrl ? (
                <button
                  type="button"
                  className="h-full w-full cursor-zoom-in"
                  aria-label={t("composer.preview", { label: image.name })}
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
              {snapShotContext && image.status !== "uploading" ? (
                <div
                  data-snapshot-context-badge="true"
                  className="pointer-events-none absolute inset-x-0 bottom-0 flex items-center justify-between gap-1 bg-linear-to-t from-black/85 via-black/60 to-transparent px-1.5 pb-1 pt-3 text-white"
                >
                  <div className="min-w-0 flex-1">
                    {snapShotLabel ? (
                      <div className="truncate text-3xs font-medium leading-3">{snapShotLabel}</div>
                    ) : null}
                    {snapShotContext.windowTitle &&
                    snapShotContext.windowTitle.trim() !== snapShotLabel ? (
                      <div className="truncate text-xs leading-3.5 text-white/75">
                        {snapShotContext.windowTitle.trim()}
                      </div>
                    ) : null}
                  </div>
                  {snapShotContext.accessibilitySummary?.trim() ? (
                    <Popover>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <PopoverTrigger
                              render={
                                <Button
                                  type="button"
                                  variant="overlay"
                                  size="icon-micro"
                                  data-snapshot-context-trigger="true"
                                  className="pointer-events-auto shrink-0"
                                  aria-label={t("composer.snapshotAccessibility")}
                                  onClick={(event) => event.stopPropagation()}
                                />
                              }
                            />
                          }
                        >
                          <TextIcon className="size-3" aria-hidden="true" />
                        </TooltipTrigger>
                        <TooltipPopup side="top">{t("composer.snapshotContext")}</TooltipPopup>
                      </Tooltip>
                      <PopoverPopup side="top" align="center" width="md">
                        <div className="max-h-64 space-y-1.5 overflow-y-auto text-xs">
                          <PopoverTitle>{t("composer.snapshotContext")}</PopoverTitle>
                          {snapShotContext.appName ? (
                            <div className="text-secondary-label">
                              {t("composer.snapshotApp", { name: snapShotContext.appName })}
                            </div>
                          ) : null}
                          {snapShotContext.windowTitle ? (
                            <div className="text-secondary-label">
                              {t("composer.snapshotWindow", { name: snapShotContext.windowTitle })}
                            </div>
                          ) : null}
                          <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-sm border border-border/70 bg-muted/45 p-2 font-mono text-2xs leading-4 text-foreground">
                            {snapShotContext.accessibilitySummary}
                          </pre>
                        </div>
                      </PopoverPopup>
                    </Popover>
                  ) : null}
                </div>
              ) : null}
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
                        aria-label={t("composer.retryUpload", { name: image.name })}
                      />
                    }
                  >
                    <RefreshIcon />
                  </TooltipTrigger>
                  <TooltipPopup side="top">{image.reason ?? t("composer.uploadFailed")}</TooltipPopup>
                </Tooltip>
              ) : image.status === "failed" ? (
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <span
                        role="img"
                        aria-label={image.reason ?? t("composer.attachmentFailed")}
                        className="absolute bottom-1 left-1 inline-flex items-center justify-center rounded-sm bg-background/85 p-0.5 text-destructive"
                      >
                        <CircleAlertIcon className="size-3" />
                      </span>
                    }
                  />
                  <TooltipPopup side="top">{image.reason ?? t("composer.attachmentFailed")}</TooltipPopup>
                </Tooltip>
              ) : null}
              <Button
                variant="media-close"
                size="icon-xs"
                className="absolute right-1 top-1"
                onClick={() => onRemove(image.id)}
                aria-label={t("composer.remove", { label: image.name })}
              >
                <XIcon />
              </Button>
            </div>
            );
          })}
          {videos.map((video) => {
            const safeVideoUrl = sanitizeMediaUrl(video.previewUrl, "video");
            const videoDelivery = showVideoDeliveryHint
              ? classifyVideoDelivery(videoInput ?? null, {
                  mimeType: videoMimeType(video) ?? video.mimeType,
                  sizeBytes: video.sizeBytes,
                })
              : null;
            const pathOnlyTooltip =
              videoDelivery?.mode === "path-only"
                ? videoDelivery.reason === "too-large" && videoDelivery.maxBytes !== null
                  ? t("composer.videoPathOnlyTooLarge", { limit: formatAttachmentSize(videoDelivery.maxBytes) })
                  : videoDelivery.reason === "unsupported-format"
                    ? t("composer.videoPathOnlyFormat")
                    : t("composer.videoPathOnlyModel")
                : null;
            return (
              <div
                key={video.id}
                data-composer-attachment={video.id}
                data-attachment-type="video"
                data-attachment-status={video.status}
                data-video-delivery={videoDelivery?.mode}
                className="group/attachment relative h-16 w-16 shrink-0 overflow-hidden rounded-lg border border-border/80 bg-black"
              >
                <button
                  type="button"
                  disabled={!safeVideoUrl}
                  className="relative flex h-full w-full cursor-zoom-in items-center justify-center text-white disabled:cursor-default"
                  aria-label={t("chat.playVideo", { name: video.name })}
                  onClick={() => openVideoPreview(video)}
                >
                  {safeVideoUrl ? (
                    <>
                      <video
                        src={safeVideoUrl}
                        muted
                        playsInline
                        preload="metadata"
                        aria-hidden="true"
                        className="pointer-events-none absolute inset-0 h-full w-full object-cover"
                        onLoadedMetadata={(event) => prepareVideoFirstFrame(event.currentTarget)}
                      />
                      <span className="pointer-events-none absolute inset-0 bg-linear-to-t from-black/70 via-black/15 to-black/10" />
                    </>
                  ) : null}
                  <PlayIcon aria-hidden="true" className="relative z-10 size-3.5 fill-current drop-shadow-md" />
                </button>
                {video.status === "uploading" ? (
                  <span className="pointer-events-none absolute inset-x-0 bottom-0 bg-background/85 px-1 text-center text-3xs text-foreground">
                    {formatAttachmentUploadProgress(video.progress ?? 0)}
                  </span>
                ) : pathOnlyTooltip && video.status !== "failed" ? (
                  <Tooltip>
                    <TooltipTrigger
                      render={
                        <span
                          data-video-path-only-badge="true"
                          className="absolute inset-x-0 bottom-0 truncate bg-background/85 px-1 text-center text-3xs text-foreground"
                        >
                          {t("composer.videoPathOnly")}
                        </span>
                      }
                    />
                    <TooltipPopup side="top">{pathOnlyTooltip}</TooltipPopup>
                  </Tooltip>
                ) : null}
                {video.status === "failed" && video.retryable && onRetry ? (
                  <Tooltip>
                    <TooltipTrigger
                      render={
                        <Button
                          variant="overlay"
                          size="icon-xs"
                          className="absolute bottom-1 left-1"
                          onClick={() => onRetry(video.id)}
                          aria-label={t("composer.retryUpload", { name: video.name })}
                        />
                      }
                    >
                      <RefreshIcon />
                    </TooltipTrigger>
                    <TooltipPopup side="top">{video.reason ?? t("composer.uploadFailed")}</TooltipPopup>
                  </Tooltip>
                ) : video.status === "failed" ? (
                  <Tooltip>
                    <TooltipTrigger
                      render={
                        <span
                          role="img"
                          aria-label={video.reason ?? t("composer.attachmentFailed")}
                          className="absolute bottom-1 left-1 inline-flex items-center justify-center rounded-sm bg-background/85 p-0.5 text-destructive"
                        >
                          <CircleAlertIcon className="size-3" />
                        </span>
                      }
                    />
                    <TooltipPopup side="top">{video.reason ?? t("composer.attachmentFailed")}</TooltipPopup>
                  </Tooltip>
                ) : null}
                <Button
                  variant="media-close"
                  size="icon-xs"
                  className="absolute right-1 top-1"
                  onClick={() => onRemove(video.id)}
                  aria-label={t("composer.remove", { label: video.name })}
                >
                  <XIcon />
                </Button>
              </div>
            );
          })}
        </div>
      ) : null}
      {failedMediaReason ? (
        <p role="alert" data-composer-attachment-error="true" className="mb-2 text-xs text-destructive">
          {failedMediaReason}
        </p>
      ) : null}
      {files.length > 0 ? (
        <div data-composer-attachment-files="true" className="mb-3 flex flex-col gap-1">
          {files.map((file) => {
            const audioMime = audioMimeType(file);
            const audioDelivery =
              showAudioDeliveryHint && audioMime !== null
                ? classifyAudioDelivery(audioInput ?? null, {
                    mimeType: audioMime,
                    sizeBytes: file.sizeBytes,
                  })
                : null;
            const audioPathOnlyTooltip =
              audioDelivery?.mode === "path-only"
                ? audioDelivery.reason === "too-large" && audioDelivery.maxBytes !== null
                  ? t("composer.audioPathOnlyTooLarge", { limit: formatAttachmentSize(audioDelivery.maxBytes) })
                  : audioDelivery.reason === "unsupported-format"
                    ? t("composer.audioPathOnlyFormat")
                    : t("composer.audioPathOnlyModel")
                : null;
            return (
              <div
                key={file.id}
                data-composer-attachment={file.id}
                data-attachment-type="file"
                data-attachment-status={file.status}
                data-audio-delivery={audioDelivery?.mode}
                className="flex min-w-0 items-center gap-2 py-1 text-sm text-foreground"
              >
                <PierreEntryIcon
                  pathValue={file.name}
                  kind="file"
                  mimeType={file.mimeType}
                  theme={resolvedTheme}
                />
                <span className="min-w-0 flex-1 truncate text-left">{file.name}</span>
                {audioPathOnlyTooltip && file.status !== "uploading" && file.status !== "failed" ? (
                  <Tooltip>
                    <TooltipTrigger
                      render={
                        <span
                          data-audio-path-only-badge="true"
                          className="shrink-0 rounded-sm border border-border/70 bg-muted/60 px-1.5 py-0.5 text-3xs text-secondary-label"
                        >
                          {t("composer.audioPathOnly")}
                        </span>
                      }
                    />
                    <TooltipPopup side="top">{audioPathOnlyTooltip}</TooltipPopup>
                  </Tooltip>
                ) : null}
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
                      ? (file.reason ?? t("composer.uploadFailed"))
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
                          aria-label={t("composer.retryUpload", { name: file.name })}
                        />
                      }
                    >
                      <RefreshIcon />
                    </TooltipTrigger>
                    <TooltipPopup side="top">{file.reason ?? t("composer.uploadFailed")}</TooltipPopup>
                  </Tooltip>
                ) : null}
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={() => onRemove(file.id)}
                  aria-label={t("composer.remove", { label: file.name })}
                >
                  <XIcon />
                </Button>
              </div>
            );
          })}
        </div>
      ) : null}
      <ExpandedImageDialog preview={expandedPreview} onClose={() => setExpandedPreview(null)} />
    </div>
  );
}
