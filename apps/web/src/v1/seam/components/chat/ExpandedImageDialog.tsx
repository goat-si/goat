import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F, wp7 / Wave 2C): replaces v1 apps/web/src/components/chat/ExpandedImageDialog.tsx @916b5cc.
// Accessible lightbox dialog for inspecting workspace/tool-output/markdown images and videos with keyboard navigation
// (Escape / ArrowLeft / ArrowRight), zoom toggle, retry on load failure, and strict URL scheme sanitization.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronLeftIcon, ChevronRightIcon, XIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { v1PortalRoot } from "../../base-ui/portalRoot.ts";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import type { ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";

export interface ExpandedImageDialogProps {
  readonly preview: ExpandedImagePreview | null;
  readonly onClose: () => void;
}

export const ExpandedImageDialog = memo(function ExpandedImageDialog({
  preview,
  onClose,
}: ExpandedImageDialogProps) {
  const t = useWebT();
  const [imageOffset, setImageOffset] = useState(0);
  const [zoomed, setZoomed] = useState(false);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);

  const imageCount = preview?.images.length ?? 0;
  const index =
    preview && imageCount > 0
      ? (((preview.index + imageOffset) % imageCount) + imageCount) % imageCount
      : 0;
  const item = preview?.images[index] ?? null;

  const revokeTimersRef = useRef<Map<ExpandedImagePreview, ReturnType<typeof setTimeout>>>(new Map());

  useEffect(() => {
    setImageOffset(0);
    setZoomed(false);
    setFailedSrc(null);
  }, [preview]);

  useEffect(() => {
    if (!preview) return;
    const pending = revokeTimersRef.current.get(preview);
    if (pending !== undefined) {
      clearTimeout(pending);
      revokeTimersRef.current.delete(preview);
    }
    return () => {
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

  const navigate = useCallback(
    (delta: -1 | 1) => {
      if (imageCount <= 1) return;
      setZoomed(false);
      setFailedSrc(null);
      setImageOffset((cur) => cur + delta);
    },
    [imageCount],
  );

  useEffect(() => {
    if (!preview || !item) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposingEvent(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        onClose();
      } else if (event.key === "ArrowLeft" && imageCount > 1) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        navigate(-1);
      } else if (event.key === "ArrowRight" && imageCount > 1) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        navigate(1);
      }
    };
    window.addEventListener("keydown", onKey, { capture: true });
    return () => window.removeEventListener("keydown", onKey, { capture: true });
  }, [preview, item, imageCount, navigate, onClose]);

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

  const handleRetry = () => {
    if (!asset || retrying) return;
    setRetrying(true);
    void refreshAsset()
      .then((nextUrl) => {
        if (nextUrl) setFailedSrc(null);
      })
      .finally(() => setRetrying(false));
  };

  if (!preview || !item) return null;

  const dialog = (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={item.name || t("chat.mediaPreview")}
      data-expanded-image-dialog=""
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-xs"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="flex max-h-[90vh] max-w-[92vw] flex-col overflow-hidden rounded-xl border border-border/80 bg-background shadow-2xl">
        <div className="flex items-center justify-between gap-3 border-b border-border/60 px-4 py-2.5">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="truncate text-sm font-medium text-foreground">
              {item.name || t("chat.mediaPreview")}
            </h2>
            {imageCount > 1 ? (
              <span data-expanded-image-counter="" className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {index + 1} / {imageCount}
              </span>
            ) : null}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {item.actionsSource?.onOpenFile ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => {
                  item.actionsSource?.onOpenFile?.();
                  onClose();
                }}
              >
                {t("chat.openFile")}
              </Button>
            ) : null}
            {mediaKind === "image" && safeSrc ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                aria-pressed={zoomed}
                onClick={() => setZoomed((z) => !z)}
              >
                {t(zoomed ? "chat.mediaFit" : "chat.mediaZoom")}
              </Button>
            ) : null}
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={t("screenCell.closePreviewAria")}
              onClick={onClose}
            >
              <XIcon className="size-4" aria-hidden="true" />
            </Button>
          </div>
        </div>
        <div className="relative flex min-h-[14rem] max-h-[80vh] max-w-[90vw] items-center justify-center overflow-auto bg-muted/30 p-4">
          {imageCount > 1 ? (
            <Button
              type="button"
              size="icon-sm"
              variant="outline"
              aria-label={t("chat.previousImage")}
              className="absolute left-3 z-10 rounded-full bg-background/90"
              onClick={() => navigate(-1)}
            >
              <ChevronLeftIcon className="size-4" aria-hidden="true" />
            </Button>
          ) : null}
          {!safeSrc || failedSrc === safeSrc || retrying ? (
            <div role="alert" className="flex flex-col items-center gap-2 px-6 py-8 text-center text-sm text-muted-foreground">
              <span>{t(mediaKind === "video" ? "chat.videoLoadFailed" : "chat.imageLoadFailed")}</span>
              {asset ? (
                <Button type="button" size="xs" variant="outline" disabled={retrying} onClick={handleRetry}>
                  {t(retrying ? "search.retrying" : "status.action.retry")}
                </Button>
              ) : null}
            </div>
          ) : mediaKind === "video" ? (
            <video
              src={safeSrc}
              controls
              autoPlay={item.autoPlay ?? false}
              className="max-h-[72vh] max-w-[82vw] rounded-lg border border-border/60"
              onError={() => setFailedSrc(safeSrc)}
            />
          ) : (
            <img
              src={safeSrc}
              alt={item.name}
              onClick={() => setZoomed((z) => !z)}
              onError={() => setFailedSrc(safeSrc)}
              className={
                zoomed
                  ? "max-w-none cursor-zoom-out rounded-lg"
                  : "max-h-[72vh] max-w-[82vw] cursor-zoom-in rounded-lg object-contain"
              }
            />
          )}
          {imageCount > 1 ? (
            <Button
              type="button"
              size="icon-sm"
              variant="outline"
              aria-label={t("chat.nextImage")}
              className="absolute right-3 z-10 rounded-full bg-background/90"
              onClick={() => navigate(1)}
            >
              <ChevronRightIcon className="size-4" aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(dialog, v1PortalRoot()) : dialog;
});
