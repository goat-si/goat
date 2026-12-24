// Seam (lane F, wp7 / Wave 2C / goat2_chat_media_parity S1): replaces v1
// apps/web/src/components/chat/ExpandedImageDialog.tsx @98ff572b9c2.
// Accessible lightbox dialog for inspecting workspace/tool-output/markdown/screen-cell images and
// videos with 1x-8x ZoomableImage pan/pinch/wheel/keyboard zoom, turn gallery navigation & touch
// swipe, thumbnail filmstrip, Copy image / Save / Share / Open file actions, MediaActions context
// menu, MediaVideoPlayer playback, backdrop drag safety, IME-guarded keyboard handling, focus
// return, and strict URL scheme sanitization.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, useEffect, useInsertionEffect, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import { useWebT } from "../../i18n/index.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CopyIcon,
  DownloadIcon,
  ExternalLinkIcon,
  MinusIcon,
  PlusIcon,
  RotateCwIcon,
  TriangleAlertIcon,
  XIcon,
} from "../solar";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { MediaActions, type MediaActionSource } from "../media/MediaActions.tsx";
import { MediaVideoPlayer } from "../media/MediaVideoPlayer.tsx";
import { OpenMediaLink } from "../media/OpenMediaLink.tsx";
import { downloadMedia, readMediaPng } from "../media/mediaContent.ts";
import { isContextMenuOpen } from "../../contextMenuFallback.ts";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { v1PortalRoot } from "../../popup/base-ui/portalRoot.ts";
import { sanitizeMediaUrl } from "../../timeline/assetUrl.ts";
import { installTimelineThreadScope } from "../../timeline/hostItems.ts";
import { useTimelineThreadId, useTimelineWorkspaceRoot } from "../../timeline/threadContext.ts";
import type { ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import { ZoomableImage, type ZoomableImageHandle } from "./ZoomableImage.tsx";

export interface ExpandedImageDialogProps {
  readonly preview: ExpandedImagePreview | null;
  readonly onClose: () => void;
}

function canCopyImageToClipboard(): boolean {
  return (
    typeof navigator !== "undefined" &&
    typeof navigator.clipboard?.write === "function" &&
    typeof ClipboardItem !== "undefined"
  );
}

function canShareMedia(): boolean {
  return typeof navigator !== "undefined" && typeof navigator.share === "function";
}

function sanitizeThumbnailSrc(item: ExpandedImageItem): string | null {
  if (item.type === "video") return null;
  return sanitizeMediaUrl(item.src, "image");
}

export const ExpandedImageDialog = memo(function ExpandedImageDialog({
  preview,
  onClose,
}: ExpandedImageDialogProps) {
  const t = useWebT();
  const timelineThreadId = useTimelineThreadId();
  const timelineCwd = useTimelineWorkspaceRoot();
  const scopedThreadId = preview?.threadId ?? timelineThreadId;
  const scopedCwd =
    preview?.threadId && preview.threadId !== timelineThreadId ? null : timelineCwd;
  const [prevPreview, setPrevPreview] = useState<ExpandedImagePreview | null>(preview);
  const [imageOffset, setImageOffset] = useState(0);
  const [zoomLevel, setZoomLevel] = useState(1);
  const [dimensions, setDimensions] = useState<{ readonly width: number; readonly height: number } | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [retrying, setRetrying] = useState(false);
  const [copied, setCopied] = useState(false);
  const [saving, setSaving] = useState(false);

  if (preview !== prevPreview) {
    setPrevPreview(preview);
    setImageOffset(0);
    setZoomLevel(1);
    setDimensions(null);
    setFailedSrc(null);
    setLoadAttempt(0);
    setCopied(false);
  }

  const imageCount = preview?.images.length ?? 0;
  const index =
    preview && imageCount > 0
      ? (((preview.index + imageOffset) % imageCount) + imageCount) % imageCount
      : 0;
  const item = preview?.images[index] ?? null;

  const zoomableRef = useRef<ZoomableImageHandle | null>(null);
  const openerRef = useRef<{ readonly target: HTMLElement | null; readonly focusVisible: boolean }>({
    target: null,
    focusVisible: false,
  });
  const emptyAreaPressRef = useRef(false);
  const touchSwipeRef = useRef<{ readonly x: number; readonly y: number } | null>(null);
  const revokeTimersRef = useRef<Map<ExpandedImagePreview, ReturnType<typeof setTimeout>>>(new Map());
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // ratchet-allow react-effect-hooks -- records the opener when a preview commits, before any layout effect (the dialog's focus move) runs, so closing returns focus there.
  useInsertionEffect(() => {
    if (preview && openerRef.current.target === null && typeof document !== "undefined") {
      const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      openerRef.current = {
        target: active,
        focusVisible: active?.matches(":focus-visible") ?? false,
      };
    } else if (!preview && openerRef.current.target !== null) {
      openerRef.current = { target: null, focusVisible: false };
    }
  });

  const closeDialog = () => {
    if (copyTimerRef.current !== null) {
      clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
    const { target, focusVisible } = openerRef.current;
    openerRef.current = { target: null, focusVisible: false };
    flushSync(() => onClose());
    if (target?.isConnected) {
      try {
        target.focus({ preventScroll: true, ...(focusVisible ? { focusVisible: true } : {}) } as FocusOptions);
      } catch {
        target.focus({ preventScroll: true });
      }
    }
  };

  const navigate = (delta: -1 | 1) => {
    if (imageCount <= 1) return;
    setZoomLevel(1);
    setDimensions(null);
    setFailedSrc(null);
    setCopied(false);
    setImageOffset((cur) => cur + delta);
  };

  const selectIndex = (targetIndex: number) => {
    if (!preview || imageCount <= 1) return;
    setZoomLevel(1);
    setDimensions(null);
    setFailedSrc(null);
    setCopied(false);
    setImageOffset(targetIndex - preview.index);
  };

  useEffect(() => {
    if (!preview) return;
    const pending = revokeTimersRef.current.get(preview);
    if (pending !== undefined) {
      clearTimeout(pending);
      revokeTimersRef.current.delete(preview);
    }
    return () => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
      // Defer revocation by one macrotask so React StrictMode's synchronous double-effect
      // cancels the timer on remount instead of revoking a still-mounted blob: URL.
      const timer = setTimeout(() => {
        revokeTimersRef.current.delete(preview);
        for (const entry of preview.images) {
          if (entry.ownsSrc && entry.src && entry.src.startsWith("blob:")) {
            try {
              URL.revokeObjectURL(entry.src);
            } catch {
              // ignore
            }
          }
        }
      }, 0);
      revokeTimersRef.current.set(preview, timer);
    };
  }, [preview]);

  useEffect(() => {
    if (!preview || !item) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event) || isContextMenuOpen()) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        closeDialog();
        return;
      }
      if (event.target instanceof HTMLVideoElement) return;
      if (zoomableRef.current?.pan(event.key)) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        return;
      }
      if (event.key === "ArrowLeft" && imageCount > 1) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        navigate(-1);
      } else if (event.key === "ArrowRight" && imageCount > 1) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        navigate(1);
      } else if (!event.ctrlKey && !event.metaKey && !event.altKey && item.type !== "video") {
        if (event.key === "+" || event.key === "=") {
          event.preventDefault();
          event.stopPropagation();
          event.stopImmediatePropagation();
          zoomableRef.current?.zoomIn();
        } else if (event.key === "-") {
          event.preventDefault();
          event.stopPropagation();
          event.stopImmediatePropagation();
          zoomableRef.current?.zoomOut();
        } else if (event.key === "0") {
          event.preventDefault();
          event.stopPropagation();
          event.stopImmediatePropagation();
          zoomableRef.current?.resetZoom();
        }
      }
    };
    window.addEventListener("keydown", onKey, { capture: true });
    return () => window.removeEventListener("keydown", onKey, { capture: true });
  }, [preview, item, imageCount]);

  const asset = item?.actionsSource?.asset;
  const assetState = useAssetUrlState(
    asset?.environmentId ?? null,
    asset?.resource ?? null,
  );
  const refreshAsset = useAssetUrlRefresh(
    asset?.environmentId ?? null,
    asset?.resource ?? null,
  );

  const mediaKind = item?.type === "video" ? "video" : "image";
  const rawSrc =
    asset && assetState._tag === "Success"
      ? assetState.url + (item?.srcFragment ?? "")
      : (item?.src ?? null);
  const safeSrc = sanitizeMediaUrl(rawSrc, mediaKind);
  const isResolving = asset !== undefined && assetState._tag === "Loading" && safeSrc === null;
  const mediaFailed = !isResolving && (!safeSrc || failedSrc === safeSrc);

  const resolveFreshActionUrl = async (): Promise<string> => {
    if (asset) {
      const refreshed = await refreshAsset();
      const safeRefreshed = sanitizeMediaUrl(refreshed, mediaKind);
      if (safeRefreshed) return safeRefreshed;
    }
    if (safeSrc) return safeSrc;
    throw new Error(t(mediaKind === "video" ? "chat.videoLoadFailed" : "chat.imageLoadFailed"));
  };

  const handleRetry = () => {
    if (retrying) return;
    if (!asset) {
      setFailedSrc(null);
      setLoadAttempt((n) => n + 1);
      return;
    }
    setRetrying(true);
    void refreshAsset()
      .then((nextUrl) => {
        if (nextUrl) {
          setFailedSrc(null);
          setLoadAttempt((n) => n + 1);
        }
      })
      .finally(() => setRetrying(false));
  };

  const handleCopyImage = () => {
    if (!safeSrc || mediaKind !== "image" || !canCopyImageToClipboard()) return;
    // Start the clipboard write synchronously inside the user gesture so async fetch/PNG conversion
    // never trips browser gesture-expiry checks.
    const pngPromise = resolveFreshActionUrl().then(readMediaPng);
    void navigator.clipboard
      .write([new ClipboardItem({ "image/png": pngPromise })])
      .then(() => {
        setCopied(true);
        if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => setCopied(false), 1600);
        toastManager.add({ type: "success", title: t("chat.mediaImageCopied") });
      })
      .catch((error: unknown) => {
        toastManager.add({
          type: "error",
          title: t("chat.mediaCopyImageFailed"),
          description: error instanceof Error ? error.message : undefined,
        });
      });
  };

  const handleSave = () => {
    if ((!safeSrc && !asset) || saving || !item) return;
    setSaving(true);
    void resolveFreshActionUrl()
      .then((url) => downloadMedia(url, item.name || mediaKind))
      .then(() => {
        toastManager.add({ type: "success", title: t("chat.mediaDownloadStarted") });
      })
      .catch((error: unknown) => {
        toastManager.add({
          type: "error",
          title: t("chat.mediaSaveFailed"),
          description: error instanceof Error ? error.message : undefined,
        });
      })
      .finally(() => setSaving(false));
  };

  const handleShare = () => {
    if (!safeSrc || !item || !canShareMedia()) return;
    const shareTitle = item.name || t("chat.mediaPreview");
    void resolveFreshActionUrl()
      .then(async (url) => {
        if (mediaKind === "image" && typeof File !== "undefined") {
          try {
            const png = await readMediaPng(url);
            const file = new File([png], shareTitle.endsWith(".png") ? shareTitle : `${shareTitle}.png`, {
              type: "image/png",
            });
            if (typeof navigator.canShare === "function" && navigator.canShare({ files: [file] })) {
              await navigator.share({ title: shareTitle, files: [file] });
              return;
            }
          } catch {
            // Fall back to sharing the URL when file sharing is unsupported or blocked by CORS.
          }
        }
        const safeOriginalUrl = sanitizeMediaUrl(item.originalUrl ?? null, mediaKind);
        const shareUrl =
          safeOriginalUrl && /^https?:\/\//i.test(safeOriginalUrl)
            ? safeOriginalUrl
            : /^https?:\/\//i.test(url)
              ? url
              : undefined;
        await navigator.share(shareUrl ? { title: shareTitle, url: shareUrl } : { title: shareTitle });
      })
      .catch((error: unknown) => {
        if (error instanceof DOMException && error.name === "AbortError") return;
      });
  };

  if (!preview || !item) return null;

  const prevAria = preview.labels?.previousAria ?? t("chat.previousImage");
  const nextAria = preview.labels?.nextAria ?? t("chat.nextImage");
  const dialogAria = preview.labels?.dialogAria ?? (item.name || t("chat.mediaPreview"));
  const isScreenCell = preview.labels?.counterKind === "screen-cell";

  const actionsSource: MediaActionSource = item.actionsSource
    ? {
        ...item.actionsSource,
        src: safeSrc,
        ...(item.actionsSource.onOpenFile
          ? {
              onOpenFile: () => {
                item.actionsSource?.onOpenFile?.();
                closeDialog();
              },
            }
          : {}),
      }
    : {
        kind: mediaKind,
        name: item.name || t("chat.mediaPreview"),
        src: safeSrc,
      };

  const showCopyButton = mediaKind === "image" && Boolean(safeSrc) && !mediaFailed && canCopyImageToClipboard();
  const showSaveButton = Boolean(safeSrc || asset) && !mediaFailed;
  const showShareButton = Boolean(safeSrc) && !mediaFailed && canShareMedia();
  const zoomPercent = Math.round(zoomLevel * 100);

  const stageContent = isResolving ? (
    <div
      role="status"
      aria-label={t(mediaKind === "video" ? "chat.loadingVideo" : "chat.loadingImage")}
      className="flex aspect-video w-[min(72vw,36rem)] items-center justify-center rounded-lg border border-border/60 bg-muted/60 text-xs text-muted-foreground animate-pulse"
    >
      {t(mediaKind === "video" ? "chat.loadingVideo" : "chat.loadingImage")}
    </div>
  ) : mediaFailed || retrying || !safeSrc ? (
    <div
      role="alert"
      className="flex flex-col items-center gap-2.5 px-6 py-8 text-center text-sm text-muted-foreground"
    >
      <TriangleAlertIcon aria-hidden="true" className="size-5 shrink-0" />
      <span>{t(mediaKind === "video" ? "chat.videoLoadFailed" : "chat.imageLoadFailed")}</span>
      <div className="flex flex-wrap items-center justify-center gap-2">
        <Button type="button" size="xs" variant="outline" disabled={retrying} onClick={handleRetry}>
          <RotateCwIcon aria-hidden="true" className="size-3" />
          <span>{t(retrying ? "search.retrying" : "status.action.retry")}</span>
        </Button>
        {item.originalUrl ? <OpenMediaLink originalUrl={item.originalUrl} /> : null}
      </div>
    </div>
  ) : mediaKind === "video" ? (
    <MediaVideoPlayer
      key={`${index}:${safeSrc}:${loadAttempt}`}
      src={safeSrc}
      label={item.name || t("chat.mediaPreview")}
      originalUrl={item.originalUrl}
      autoPlay={item.autoPlay ?? false}
      preload="metadata"
      className="w-[min(84vw,60rem)]"
      videoClassName="max-h-[72vh] rounded-lg border border-border/60"
      onRetry={asset ? () => refreshAsset() : undefined}
      actionsSource={actionsSource}
    />
  ) : (
    <MediaActions source={actionsSource}>
      <div className="flex items-center justify-center">
        <ZoomableImage
          ref={zoomableRef}
          key={`${index}:${safeSrc}:${loadAttempt}`}
          src={safeSrc}
          name={item.name || t("chat.mediaPreview")}
          mimeType={item.mimeType}
          onZoomChange={setZoomLevel}
          onDimensionsChange={setDimensions}
          onError={() => setFailedSrc(safeSrc)}
        />
      </div>
    </MediaActions>
  );

  const attachDialog = (node: HTMLDivElement | null) => {
    if (!node) return;
    const stopScope = scopedThreadId ? installTimelineThreadScope(scopedThreadId, scopedCwd) : undefined;
    if (typeof document !== "undefined" && !isContextMenuOpen() && !node.contains(document.activeElement)) {
      node.focus({ preventScroll: true });
    }
    return () => {
      stopScope?.();
    };
  };

  const dialog = (
    <div
      ref={attachDialog}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label={dialogAria}
      data-expanded-image-dialog=""
      className="fixed inset-0 z-modal-raised flex items-center justify-center bg-black/75 p-2 sm:p-4 outline-none"
      onPointerDown={(event) => {
        emptyAreaPressRef.current = event.target === event.currentTarget;
      }}
      onPointerUp={(event) => {
        if (event.target !== event.currentTarget) emptyAreaPressRef.current = false;
      }}
      onClick={(event) => {
        if (emptyAreaPressRef.current && event.target === event.currentTarget) {
          closeDialog();
        }
        emptyAreaPressRef.current = false;
      }}
    >
      <div className="flex max-h-[94vh] max-w-[96vw] sm:max-w-[92vw] flex-col overflow-hidden rounded-(--radius-menu) border border-[var(--goat2-overlay-border-dialog)] bg-[var(--goat2-overlay-dialog-surface)] text-foreground shadow-[var(--goat2-overlay-shadow-dialog)]">
        <div className="flex items-center justify-between gap-2 border-b border-[var(--goat2-overlay-divider)] px-3 py-2 sm:px-4 sm:py-2.5">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="truncate text-sm font-medium text-foreground">
              {item.name || t("chat.mediaPreview")}
            </h2>
            {imageCount > 1 ? (
              <span
                data-expanded-image-counter=""
                data-screen-cell-counter={isScreenCell ? "" : undefined}
                aria-live="polite"
                className="shrink-0 text-xs text-muted-foreground tabular-nums"
              >
                {index + 1} / {imageCount}
              </span>
            ) : null}
            {dimensions ? (
              <span
                data-expanded-image-dimensions=""
                className="hidden shrink-0 font-mono text-xs text-muted-foreground sm:inline tabular-nums"
              >
                {dimensions.width} × {dimensions.height}
              </span>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {mediaKind === "image" && safeSrc && !mediaFailed ? (
              <div className="flex items-center gap-0.5 rounded-md border border-border/70 bg-muted/40 p-0.5">
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost"
                  disabled={zoomLevel <= 1}
                  aria-label={t("chat.mediaZoomOut")}
                  onClick={() => zoomableRef.current?.zoomOut()}
                >
                  <MinusIcon aria-hidden="true" className="size-3.5" />
                </Button>
                <Button
                  type="button"
                  size="xs"
                  variant="ghost"
                  aria-pressed={zoomLevel > 1}
                  aria-label={zoomLevel > 1 ? t("chat.mediaZoomReset") : t("chat.mediaZoom")}
                  data-expanded-image-zoom-label=""
                  className="min-w-10 px-1.5 font-mono text-xs tabular-nums"
                  onClick={() => zoomableRef.current?.toggleZoom()}
                >
                  {zoomLevel > 1 ? `${zoomPercent}%` : t("chat.mediaFit")}
                </Button>
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost"
                  disabled={zoomLevel >= 8}
                  aria-label={t("chat.mediaZoomIn")}
                  onClick={() => zoomableRef.current?.zoomIn()}
                >
                  <PlusIcon aria-hidden="true" className="size-3.5" />
                </Button>
              </div>
            ) : null}
            {showCopyButton ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                aria-label={t("chat.mediaCopyImage")}
                data-expanded-image-copy=""
                onClick={handleCopyImage}
              >
                {copied ? <CheckIcon className="size-3.5" aria-hidden="true" /> : <CopyIcon className="size-3.5" aria-hidden="true" />}
                <span className="hidden sm:inline">{t(copied ? "chat.mediaImageCopied" : "chat.mediaCopyImage")}</span>
              </Button>
            ) : null}
            {showSaveButton ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={saving}
                aria-label={t("chat.mediaSaveAria", { name: item.name || t("chat.mediaPreview") })}
                data-expanded-image-save=""
                onClick={handleSave}
              >
                <DownloadIcon className="size-3.5" aria-hidden="true" />
                <span className="hidden sm:inline">{t("chat.mediaSave")}</span>
              </Button>
            ) : null}
            {showShareButton ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                aria-label={t("chat.mediaShareAria", { name: item.name || t("chat.mediaPreview") })}
                data-expanded-image-share=""
                onClick={handleShare}
              >
                <ExternalLinkIcon className="size-3.5" aria-hidden="true" />
                <span className="hidden sm:inline">{t("chat.mediaShare")}</span>
              </Button>
            ) : null}
            {item.actionsSource?.onOpenFile ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => {
                  item.actionsSource?.onOpenFile?.();
                  closeDialog();
                }}
              >
                <span>{t("chat.openFile")}</span>
              </Button>
            ) : null}
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={t("screenCell.closePreviewAria")}
              onClick={closeDialog}
            >
              <XIcon className="size-4" aria-hidden="true" />
            </Button>
          </div>
        </div>
        <div
          data-expanded-image-stage=""
          className="relative flex min-h-[14rem] max-h-[78vh] max-w-[94vw] sm:max-w-[90vw] items-center justify-center overflow-hidden bg-muted/30 p-3 sm:px-14 sm:py-4"
          onTouchStart={(event) => {
            if (imageCount <= 1 || zoomLevel > 1 || event.touches.length !== 1) {
              touchSwipeRef.current = null;
              return;
            }
            const touch = event.touches[0];
            if (touch) touchSwipeRef.current = { x: touch.clientX, y: touch.clientY };
          }}
          onTouchEnd={(event) => {
            const start = touchSwipeRef.current;
            touchSwipeRef.current = null;
            if (!start || imageCount <= 1 || zoomLevel > 1) return;
            const touch = event.changedTouches[0];
            if (!touch) return;
            const dx = touch.clientX - start.x;
            const dy = touch.clientY - start.y;
            if (Math.abs(dx) >= 48 && Math.abs(dx) > Math.abs(dy) * 1.4) {
              navigate(dx < 0 ? 1 : -1);
            }
          }}
        >
          {imageCount > 1 ? (
            <Button
              type="button"
              size="icon-sm"
              variant="outline"
              aria-label={prevAria}
              className="absolute left-2 sm:left-3 z-10 rounded-full bg-background/95 shadow-sm"
              onClick={() => navigate(-1)}
            >
              <ChevronLeftIcon className="size-4" aria-hidden="true" />
            </Button>
          ) : null}
          {stageContent}
          {imageCount > 1 ? (
            <Button
              type="button"
              size="icon-sm"
              variant="outline"
              aria-label={nextAria}
              className="absolute right-2 sm:right-3 z-10 rounded-full bg-background/95 shadow-sm"
              onClick={() => navigate(1)}
            >
              <ChevronRightIcon className="size-4" aria-hidden="true" />
            </Button>
          ) : null}
        </div>
        {imageCount > 1 ? (
          <div
            role="tablist"
            aria-label={t("chat.mediaThumbStripAria")}
            data-expanded-image-strip=""
            className="flex items-center justify-center gap-1.5 overflow-x-auto border-t border-border/60 bg-background/95 px-3 py-2"
          >
            {preview.images.map((entry, entryIndex) => {
              const thumbSrc = sanitizeThumbnailSrc(entry);
              const selected = entryIndex === index;
              return (
                <button
                  key={`${entry.name}:${entryIndex}`}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  aria-label={t("chat.mediaSelectIndex", {
                    index: entryIndex + 1,
                    total: imageCount,
                    name: entry.name || t("chat.mediaPreview"),
                  })}
                  onClick={() => selectIndex(entryIndex)}
                  className={
                    selected
                      ? "relative size-10 shrink-0 overflow-hidden rounded-md border-2 border-foreground bg-muted/60 focus-visible:outline-2 focus-visible:outline-ring"
                      : "relative size-10 shrink-0 overflow-hidden rounded-md border border-border/70 bg-muted/40 opacity-65 transition-opacity duration-[90ms] ease-out hover:duration-0 hover:opacity-100 motion-reduce:transition-none focus-visible:outline-2 focus-visible:outline-ring"
                  }
                >
                  {thumbSrc ? (
                    <img
                      src={thumbSrc}
                      alt=""
                      decoding="async"
                      loading="lazy"
                      className="size-full object-cover"
                    />
                  ) : (
                    <span className="flex size-full items-center justify-center font-mono text-xs tabular-nums text-muted-foreground">
                      {entryIndex + 1}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        ) : null}
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(dialog, v1PortalRoot()) : dialog;
});
