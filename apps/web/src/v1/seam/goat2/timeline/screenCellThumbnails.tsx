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

type CompletedLine = Extract<LogLine, { type: "item.completed" }>;
type ScreenCell = Extract<CompletedLine["item"], { type: "screen_cell" }>;
type DynamicTool = Extract<CompletedLine["item"], { type: "dynamic_tool" }>;

/** Collapse by item type and id, preserving the order of the latest log occurrences. */
export function latestCompletedItems(lines: ReadonlyArray<LogLine>): CompletedLine[] {
  const latest = new Map<string, CompletedLine>();
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const key = JSON.stringify([line.item.type, line.item.id]);
    latest.delete(key);
    latest.set(key, line);
  }
  return [...latest.values()];
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : null;
}

// Only the result/error envelope is host-authored. Never inspect its user-controlled value.
function explicitCellId(item: DynamicTool): string | null {
  if (item.outputOmitted) return null;
  const output = record(item.output);
  if (!output) return null;
  const outer = record(output.structuredContent) ?? record(output.result) ?? output;
  const envelope = outer.status === "ok" ? record(outer.value) : outer;
  if (!envelope) return null;
  const error = record(envelope.error);
  const id = envelope.cellId ?? error?.cellId;
  return typeof id === "string" && id.length > 0 ? id : null;
}

/** Screen-run tool id -> cell. Ambiguous candidates in either direction remain unmatched. */
export function screenCellAssociations(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, ScreenCell> {
  const calls: { item: DynamicTool; run: string | null; start: number; end: number; explicit: string | null }[] = [];
  const cells: { item: ScreenCell; run: string | null; start: number; end: number }[] = [];
  for (const line of latestCompletedItems(lines)) {
    const item = line.item;
    if (!isKnownTurnItem(item)) continue;
    const run = item.runId ?? line.runId ?? null;
    if (item.type === "dynamic_tool" && item.toolName != null && SCREEN_RUN_TOOL.test(item.toolName)) {
      calls.push({ item, run, start: time(item.startedAt, -Infinity), end: time(item.completedAt ?? item.updatedAt, Infinity), explicit: explicitCellId(item) });
    } else if (item.type === "screen_cell") {
      const end = time(item.completedAt, Number.NaN);
      cells.push({ item, run, start: time(item.startedAt, end), end });
    }
  }
  // Claude omits tool start timestamps. In that case the previous screen call's end is the
  // earliest this sequential call could have started; without it every later call encloses
  // every earlier cell and the one-to-one guard incorrectly drops all of them.
  const previousEnd = new Map<string, number>();
  const boundedCalls = calls.map((call) => {
    const start = call.start === -Infinity && call.run !== null
      ? previousEnd.get(call.run) ?? -Infinity
      : call.start;
    if (call.run !== null) previousEnd.set(call.run, call.end);
    return { ...call, start };
  });
  const candidates = boundedCalls.map((call) => cells.filter((cell) => {
    if (call.run === null || call.run !== cell.run) return false;
    if (call.explicit !== null) return cell.item.id === call.explicit;
    return Number.isFinite(cell.end) && call.start <= cell.start && call.end >= cell.end;
  }));
  const out = new Map<string, ScreenCell>();
  candidates.forEach((matches, index) => {
    const cell = matches[0];
    if (matches.length === 1 && cell && candidates.filter((other) => other.includes(cell)).length === 1) {
      out.set(boundedCalls[index]!.item.id, cell.item);
    }
  });
  return out;
}

type CellImages = { images: ReadonlyArray<ScreenCellImageRef>; cellStatus: string };
export function screenCellImagesByToolItem(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, CellImages> {
  const out = new Map<string, CellImages>();
  for (const [id, cell] of screenCellAssociations(lines)) {
    if (["completed", "failed", "deadline", "stopped", "resource_exhausted"].includes(cell.cellStatus) && cell.images.length > 0) {
      out.set(id, { images: cell.images.slice(0, SCREEN_CELL_MAX_IMAGES), cellStatus: cell.cellStatus });
    }
  }
  return out;
}

const NONE: ReadonlyMap<string, CellImages> = new Map();
export const ScreenCellImagesContext = createContext<ReadonlyMap<string, CellImages>>(NONE);

function skeletonAspectRatio(image: ScreenCellImageRef): string {
  const width = image.width > 0 ? image.width : 4;
  const height = image.height > 0 ? image.height : 3;
  return `${width} / ${height}`;
}

/** The thumbnails under a goat_screen_run row; nothing for any other row. */
export function ScreenCellThumbnails({ itemId }: { itemId: string | undefined }) {
  const t = useWebT();
  const cell = use(ScreenCellImagesContext).get(itemId ?? "");
  const images = cell?.images ?? [];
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
      <div className="flex flex-wrap items-start gap-2 px-0.5 pt-1" data-screen-cell-thumbnails="" data-cell-status={cell?.cellStatus}>
        {cell && cell.cellStatus !== "completed" ? (
          <span className="w-full text-xs font-medium text-destructive" role="status">
            {t(cell.cellStatus === "stopped" ? "computerUse.history.status.stopped" : "computerUse.history.status.failed")}
          </span>
        ) : null}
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
