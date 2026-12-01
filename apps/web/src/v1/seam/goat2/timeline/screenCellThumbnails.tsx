// GOAT 2 seam (P3-S thumbnails, web half / MCP-5 UX-STATE-01): a finished screen cell's thumbnails on its
// goat_screen_run tool row, as v1 showed a cell's images on that call's row (apps/server/src/cua/ComputerUseCallApps.ts
// present() + screenRow, which tie the row to its cell @916b5ccc1b2). Renders geometry-matched skeletons while URLs
// resolve, inline error + retry tiles on image failure, and an accessible lightbox dialog with keyboard navigation.
import { createContext, use, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { isKnownTurnItem, type ScreenCellImageRef } from "@goat2/contracts-rs";
import type { AssetResource } from "@goat/contracts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { LogLine } from "../../../../host/wire.ts";
import { useWebT } from "../../../../i18n/index.ts";
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  RefreshCwIcon,
  TriangleAlertIcon,
  XIcon,
} from "../../../components/solar";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { v1PortalRoot } from "../../base-ui/portalRoot.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { mintThreadAssetUrl, sanitizeMediaUrl } from "./assetUrl.ts";
import { useTimelineThreadId } from "./threadContext.ts";

/** Most thumbnails one row shows (goat2-contracts SCREEN_CELL_MAX_IMAGES). */
export const SCREEN_CELL_MAX_IMAGES = 4;

// The GOAT MCP prefixes v1 accepts for the screen-run tool (ComputerUseCallApps.ts SCREEN_RUN_TOOL).
const SCREEN_RUN_TOOL = /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat_screen_run$/iu;

const time = (at: string | null | undefined, fallback: number) => {
  const parsed = at == null ? Number.NaN : Date.parse(at);
  return Number.isNaN(parsed) ? fallback : parsed;
};

/** Tool row id -> the thumbnails of the completed cell it ran, from the thread's log lines. */
export function screenCellImagesByToolItem(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>> {
  const calls: { id: string; runId: string | null; start: number; end: number }[] = [];
  const cells: { runId: string | null; start: number; end: number; images: ReadonlyArray<ScreenCellImageRef> }[] = [];
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    const runId = item.runId ?? line.runId ?? null;
    if (item.type === "dynamic_tool" && item.toolName != null && SCREEN_RUN_TOOL.test(item.toolName)) {
      calls.push({ id: item.id, runId, start: time(item.startedAt, -Infinity), end: time(item.completedAt ?? item.updatedAt, Infinity) });
    } else if (item.type === "screen_cell" && item.cellStatus === "completed" && item.images.length > 0) {
      const end = time(item.completedAt ?? item.updatedAt, Number.NaN);
      if (Number.isNaN(end)) continue;
      cells.push({ runId, start: time(item.startedAt, end), end, images: item.images.slice(0, SCREEN_CELL_MAX_IMAGES) });
    }
  }
  const out = new Map<string, ReadonlyArray<ScreenCellImageRef>>();
  for (const cell of cells) {
    let best: (typeof calls)[number] | undefined;
    for (const call of calls) {
      // One goat_screen_run call runs exactly one cell (v1 too), so a call that already has its cell is skipped.
      if (call.runId !== cell.runId || out.has(call.id) || call.start > cell.start || call.end < cell.end) continue;
      if (best === undefined || call.start > best.start) best = call;
    }
    if (best !== undefined) out.set(best.id, cell.images);
  }
  return out;
}

const NONE: ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>> = new Map();
export const ScreenCellImagesContext = createContext<ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>>>(NONE);

function skeletonAspectRatio(image: ScreenCellImageRef): string {
  const width = image.width > 0 ? image.width : 4;
  const height = image.height > 0 ? image.height : 3;
  return `${width} / ${height}`;
}

/** The thumbnails under a goat_screen_run row; nothing for any other row. */
export function ScreenCellThumbnails({ itemId }: { itemId: string | undefined }) {
  const t = useWebT();
  const images = use(ScreenCellImagesContext).get(itemId ?? "") ?? [];
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  const resources: AssetResource[] = images.map((image, index) => ({
    _tag: "attachment",
    attachmentId: image.attachmentId,
    fileName: `screen-${index + 1}.${image.mimeType === "image/png" ? "png" : "jpg"}`,
    mimeType: image.mimeType,
  }) as AssetResource);
  const urls = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);

  const [failedIds, setFailedIds] = useState<Readonly<Record<string, boolean>>>({});
  const [timedOutIds, setTimedOutIds] = useState<Readonly<Record<string, boolean>>>({});
  const [retryCounts, setRetryCounts] = useState<Readonly<Record<string, number>>>({});
  const [refreshedUrls, setRefreshedUrls] = useState<Readonly<Record<string, string>>>({});
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const closeButtonRef = useRef<HTMLButtonElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  const imageCount = images.length;
  const activeLightboxIndex =
    lightboxIndex !== null && imageCount > 0
      ? ((lightboxIndex % imageCount) + imageCount) % imageCount
      : null;

  const pendingSignature = images
    .map((image, index) => {
      const raw = refreshedUrls[image.attachmentId] ?? urls[index];
      return raw === undefined || raw === null
        ? `${image.attachmentId}:${retryCounts[image.attachmentId] ?? 0}`
        : "";
    })
    .filter(Boolean)
    .join("|");

  // ratchet-allow react-effect-hooks -- Bounds unresolved asset URL waits so permanently failed mints transition to unavailable + retry instead of spinning forever.
  useEffect(() => {
    if (!pendingSignature) return;
    const pendingIds = pendingSignature
      .split("|")
      .map((entry) => entry.split(":")[0])
      .filter((id): id is string => Boolean(id));
    const timer = window.setTimeout(() => {
      setTimedOutIds((prev) => {
        const next = { ...prev };
        let changed = false;
        for (const id of pendingIds) {
          if (!next[id]) {
            next[id] = true;
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, 4000);
    return () => window.clearTimeout(timer);
  }, [pendingSignature]);

  // ratchet-allow react-effect-hooks -- Moves focus into the screenshot lightbox on open and restores focus to the opener on close.
  useEffect(() => {
    if (activeLightboxIndex === null) {
      openerRef.current?.focus();
      openerRef.current = null;
      return;
    }
    if (openerRef.current === null && typeof document !== "undefined" && document.activeElement instanceof HTMLElement) {
      openerRef.current = document.activeElement;
    }
    closeButtonRef.current?.focus();
  }, [activeLightboxIndex !== null]);

  // ratchet-allow react-effect-hooks -- Handles Escape and arrow navigation while the screenshot lightbox dialog is open.
  useEffect(() => {
    if (activeLightboxIndex === null || typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setLightboxIndex(null);
      } else if (event.key === "ArrowLeft" && imageCount > 1) {
        event.preventDefault();
        setLightboxIndex((cur) => (cur === null ? null : (cur - 1 + imageCount) % imageCount));
      } else if (event.key === "ArrowRight" && imageCount > 1) {
        event.preventDefault();
        setLightboxIndex((cur) => (cur === null ? null : (cur + 1) % imageCount));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [activeLightboxIndex, imageCount]);

  if (images.length === 0) return null;

  const markFailed = (attachmentId: string) => {
    setFailedIds((prev) => (prev[attachmentId] ? prev : { ...prev, [attachmentId]: true }));
  };

  const handleRetry = (attachmentId: string) => {
    setFailedIds((prev) => {
      if (!prev[attachmentId]) return prev;
      const next = { ...prev };
      delete next[attachmentId];
      return next;
    });
    setTimedOutIds((prev) => {
      if (!prev[attachmentId]) return prev;
      const next = { ...prev };
      delete next[attachmentId];
      return next;
    });
    setRetryCounts((prev) => ({ ...prev, [attachmentId]: (prev[attachmentId] ?? 0) + 1 }));
    if (client && threadId) {
      void mintThreadAssetUrl(client, threadId, attachmentId).then((minted) => {
        if (minted?.url) {
          setRefreshedUrls((prev) => ({ ...prev, [attachmentId]: minted.url }));
        } else {
          markFailed(attachmentId);
        }
      });
    }
  };

  const resolveImage = (image: ScreenCellImageRef, index: number) => {
    const rawUrl = refreshedUrls[image.attachmentId] ?? urls[index];
    const hasTimedOut = timedOutIds[image.attachmentId] === true;
    const isResolving = (rawUrl === undefined || rawUrl === null) && !hasTimedOut && failedIds[image.attachmentId] !== true;
    const safeSrc = rawUrl === undefined || rawUrl === null ? null : sanitizeMediaUrl(rawUrl);
    const isBlocked = rawUrl !== undefined && rawUrl !== null && safeSrc === null;
    const hasError = isBlocked || hasTimedOut || failedIds[image.attachmentId] === true;
    return { isResolving, safeSrc, hasError };
  };

  const activeImage = activeLightboxIndex !== null ? (images[activeLightboxIndex] ?? null) : null;
  const activeResolved =
    activeLightboxIndex !== null && activeImage !== null
      ? resolveImage(activeImage, activeLightboxIndex)
      : null;

  const lightboxDialog =
    activeLightboxIndex !== null && activeImage !== null && activeResolved !== null ? (
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t("screenCell.dialogAria", {
          current: activeLightboxIndex + 1,
          total: imageCount,
        })}
        data-screen-cell-lightbox=""
        className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-xs"
        onClick={(event) => {
          if (event.target === event.currentTarget) setLightboxIndex(null);
        }}
      >
        <div className="flex max-h-[90vh] max-w-[92vw] flex-col overflow-hidden rounded-xl border border-border/80 bg-background text-foreground shadow-2xl">
          <div className="flex items-center justify-between gap-3 border-b border-border/60 px-4 py-2.5">
            <div className="flex min-w-0 items-center gap-2">
              <span className="truncate text-sm font-medium">
                {t("screenCell.screenLabel", { index: activeLightboxIndex + 1 })}
              </span>
              <span
                data-screen-cell-counter=""
                className="shrink-0 text-xs text-muted-foreground tabular-nums"
              >
                {activeLightboxIndex + 1} / {imageCount}
              </span>
            </div>
            <button
              ref={closeButtonRef}
              type="button"
              aria-label={t("screenCell.closePreviewAria")}
              onClick={() => setLightboxIndex(null)}
              className="inline-flex size-7 items-center justify-center rounded-md border border-transparent text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            >
              <XIcon aria-hidden="true" className="size-4" />
            </button>
          </div>
          <div className="relative flex min-h-[14rem] max-h-[78vh] max-w-[88vw] items-center justify-center bg-muted/30 p-4">
            {imageCount > 1 ? (
              <button
                type="button"
                aria-label={t("screenCell.previousAria")}
                onClick={() => setLightboxIndex((activeLightboxIndex - 1 + imageCount) % imageCount)}
                className="absolute left-3 z-10 inline-flex size-8 items-center justify-center rounded-full border border-border bg-background/90 text-foreground transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
              >
                <ChevronLeftIcon aria-hidden="true" className="size-4" />
              </button>
            ) : null}

            {activeResolved.hasError || !activeResolved.safeSrc ? (
              <div
                role="alert"
                className="flex flex-col items-center gap-2 px-6 py-8 text-center text-xs text-muted-foreground"
              >
                <TriangleAlertIcon aria-hidden="true" className="size-4" />
                <span>{t("screenCell.unavailable")}</span>
                <button
                  type="button"
                  onClick={() => handleRetry(activeImage.attachmentId)}
                  className="inline-flex items-center gap-1 rounded-md border border-border bg-background px-2.5 py-1 text-xs font-medium text-foreground hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                >
                  <RefreshCwIcon aria-hidden="true" className="size-3" />
                  <span>{t("screenCell.retry")}</span>
                </button>
              </div>
            ) : (
              <img
                key={`${activeImage.attachmentId}:full:${retryCounts[activeImage.attachmentId] ?? 0}`}
                src={activeResolved.safeSrc}
                alt={t("screenCell.screenLabel", { index: activeLightboxIndex + 1 })}
                onError={() => markFailed(activeImage.attachmentId)}
                className="max-h-[72vh] max-w-[82vw] rounded-lg border border-border/60 object-contain"
              />
            )}

            {imageCount > 1 ? (
              <button
                type="button"
                aria-label={t("screenCell.nextAria")}
                onClick={() => setLightboxIndex((activeLightboxIndex + 1) % imageCount)}
                className="absolute right-3 z-10 inline-flex size-8 items-center justify-center rounded-full border border-border bg-background/90 text-foreground transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
              >
                <ChevronRightIcon aria-hidden="true" className="size-4" />
              </button>
            ) : null}
          </div>
        </div>
      </div>
    ) : null;

  return (
    <>
      <div className="flex flex-wrap items-start gap-2 px-0.5 pt-1" data-screen-cell-thumbnails="">
        {images.map((image, index) => {
          const { isResolving, safeSrc, hasError } = resolveImage(image, index);
          const attempt = retryCounts[image.attachmentId] ?? 0;

          if (isResolving) {
            return (
              <div
                key={image.attachmentId}
                role="status"
                aria-label={t("screenCell.loadingAria")}
                data-screen-cell-skeleton=""
                style={{ aspectRatio: skeletonAspectRatio(image) }}
                className="h-28 max-h-40 min-w-[7rem] max-w-[16rem] animate-pulse rounded-md border border-border/70 bg-muted/60"
              />
            );
          }

          if (hasError || safeSrc === null) {
            return (
              <div
                key={image.attachmentId}
                role="alert"
                data-screen-cell-error=""
                style={{ aspectRatio: skeletonAspectRatio(image) }}
                className="flex h-28 max-h-40 min-w-[9rem] max-w-[16rem] flex-col items-center justify-center gap-1.5 rounded-md border border-border/70 bg-muted/40 px-3 text-center text-xs text-muted-foreground"
              >
                <TriangleAlertIcon aria-hidden="true" className="size-3.5 shrink-0" />
                <span>{t("screenCell.unavailable")}</span>
                <button
                  type="button"
                  onClick={() => handleRetry(image.attachmentId)}
                  className="inline-flex items-center gap-1 rounded-md border border-border bg-background px-2 py-0.5 text-2xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                >
                  <RefreshCwIcon aria-hidden="true" className="size-3" />
                  <span>{t("screenCell.retry")}</span>
                </button>
              </div>
            );
          }

          return (
            <button
              key={image.attachmentId}
              type="button"
              aria-label={t("screenCell.openPreviewAria", { index: index + 1 })}
              data-screen-cell-thumb=""
              onClick={() => setLightboxIndex(index)}
              className="group/screen-thumb relative block cursor-zoom-in overflow-hidden rounded-md border border-border bg-background transition-colors hover:border-foreground/30 focus-visible:outline-2 focus-visible:outline-ring"
            >
              <img
                key={`${image.attachmentId}:${attempt}`}
                src={safeSrc}
                alt={t("screenCell.screenLabel", { index: index + 1 })}
                width={image.width}
                height={image.height}
                loading="lazy"
                onError={() => markFailed(image.attachmentId)}
                className="block h-auto max-h-40 w-auto max-w-[16rem] object-contain"
              />
            </button>
          );
        })}
      </div>
      {lightboxDialog !== null
        ? typeof document !== "undefined"
          ? createPortal(lightboxDialog, v1PortalRoot())
          : lightboxDialog
        : null}
    </>
  );
}
