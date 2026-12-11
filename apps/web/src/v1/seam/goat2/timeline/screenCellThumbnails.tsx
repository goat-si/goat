// GOAT 2 seam (P3-S thumbnails, web half / MCP-5 UX-STATE-01 / goat2_chat_media_parity S1):
// a finished screen cell's thumbnails on its goat_screen_run tool row, as v1 showed a cell's images
// on that call's row (apps/server/src/cua/ComputerUseCallApps.ts present() + screenRow @916b5ccc1b2).
// Renders geometry-matched skeletons while URLs resolve, inline error + retry tiles on image failure,
// and opens the unified ExpandedImageDialog (zoom, pan, copy, save, gallery swipe).
import { createContext, use, useContext, useEffect, useState } from "react";
import { isKnownTurnItem, type ScreenCellImageRef } from "@goat2/contracts-rs";
import type { AssetResource } from "@goat2/contracts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { LogLine } from "../../../../host/wire.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { RefreshCwIcon, TriangleAlertIcon } from "../../../components/solar";
import { TimelineRowCtx, type TimelineRowSharedState } from "../../../components/chat/timelineRowContext.ts";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { ExpandedImageDialog } from "../../components/chat/ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "../../components/chat/ExpandedImagePreview.tsx";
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

// Histories are immutable snapshots. Keep only the types used by the computer-use
// consumers, collapsing *before* inspecting tool names so corrections can remove a call.
const computerUseItemsCache = new WeakMap<ReadonlyArray<LogLine>, ReadonlyArray<CompletedLine>>();
export function latestComputerUseItems(lines: ReadonlyArray<LogLine>): ReadonlyArray<CompletedLine> {
  const cached = computerUseItemsCache.get(lines);
  if (cached) return cached;
  const latest = new Map<string, CompletedLine>();
  for (const line of lines) {
    if (line.type !== "item.completed") continue;
    const item = line.item;
    if (item.type !== "screen_cell" && item.type !== "dynamic_tool") continue;
    const key = JSON.stringify([item.type, item.id]);
    latest.delete(key);
    latest.set(key, line);
  }
  const result = Object.freeze([...latest.values()]);
  computerUseItemsCache.set(lines, result);
  return result;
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
  for (const line of latestComputerUseItems(lines)) {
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
    const call = boundedCalls[index];
    if (matches.length === 1 && cell && call && candidates.filter((other) => other.includes(cell)).length === 1) {
      out.set(call.item.id, cell.item);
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

  const rowCtx = useContext(TimelineRowCtx) as TimelineRowSharedState | null;
  const [failedIds, setFailedIds] = useState<Readonly<Record<string, boolean>>>({});
  const [timedOutIds, setTimedOutIds] = useState<Readonly<Record<string, boolean>>>({});
  const [retryCounts, setRetryCounts] = useState<Readonly<Record<string, number>>>({});
  const [refreshedUrls, setRefreshedUrls] = useState<Readonly<Record<string, string>>>({});
  const [localPreview, setLocalPreview] = useState<ExpandedImagePreview | null>(null);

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

  const openLightbox = (selectedIndex: number) => {
    const preview: ExpandedImagePreview = {
      images: images.map((image, idx) => {
        const resolved = resolveImage(image, idx);
        const label = t("screenCell.screenLabel", { index: idx + 1 });
        const resource = resources[idx];
        return {
          src: resolved.safeSrc,
          name: label,
          mimeType: image.mimeType,
          actionsSource: {
            kind: "image",
            name: label,
            src: resolved.safeSrc,
            ...(resource && threadId ? { asset: { environmentId: GOAT2_ENVIRONMENT_ID, resource } } : {}),
          },
        };
      }),
      index: selectedIndex,
      ...(threadId ? { threadId } : {}),
      labels: {
        previousAria: t("screenCell.previousAria"),
        nextAria: t("screenCell.nextAria"),
        counterKind: "screen-cell",
      },
    };
    if (rowCtx?.onImageExpand) {
      rowCtx.onImageExpand(preview);
    } else {
      setLocalPreview(preview);
    }
  };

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
              onClick={() => openLightbox(index)}
              className="group/screen-thumb relative block cursor-zoom-in overflow-hidden rounded-md border border-border bg-background transition-colors hover:border-foreground/30 focus-visible:outline-2 focus-visible:outline-ring"
            >
              <img
                key={`${image.attachmentId}:${attempt}`}
                src={safeSrc}
                alt={t("screenCell.screenLabel", { index: index + 1 })}
                width={image.width}
                height={image.height}
                decoding="async"
                loading="lazy"
                onError={() => markFailed(image.attachmentId)}
                className="block h-auto max-h-40 w-auto max-w-[16rem] object-contain"
              />
            </button>
          );
        })}
      </div>
      {localPreview ? (
        <ExpandedImageDialog preview={localPreview} onClose={() => setLocalPreview(null)} />
      ) : null}
    </>
  );
}
