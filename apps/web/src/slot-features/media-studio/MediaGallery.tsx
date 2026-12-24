// Media Studio gallery: every library item edge to edge in balanced, aspect-preserving columns. Actions show on hover or
// focus only; generations in flight lead the grid as skeletons in their requested shape (MediaPendingTile.tsx).
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { observeResize } from "../../uiHelpersEntry.ts";
import { useStableCallback } from "../../lib/useLatest.ts";
import {
  balanceMasonryColumns,
  mediaAspect,
  type MediaLibraryItem,
  type MediaPendingJob,
} from "@goat2/client";
import { toastManager } from "../../components/ui/toast";
import { useWebT, webT } from "../../i18n/index.ts";
import {
  AlertSmallIcon,
  DownloadIcon,
  EditPencilIcon,
  GalleryIcon,
  PlayIcon,
  ReferenceIcon,
  RerollIcon,
  StarIcon,
  TrashIcon,
} from "../../media-gen/icons.tsx";
import { HintButton, MediaRevealFrame } from "../../media-gen/HintButton.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  downloadMediaItemFile,
  exceedsHostedMediaLimit,
  formatMediaLengthLabel,
  isHostedMediaWeb,
  useMediaItemFile,
} from "../../media-gen/useMediaFileSrc.ts";
import { formatBytes } from "../../lib/formatBytes.ts";
import { EmptyState } from "../../components/ui/empty.tsx";

export interface MediaGalleryActions {
  readonly onOpen: (item: MediaLibraryItem) => void;
  readonly onToggleSaved: (item: MediaLibraryItem) => void;
  readonly onEdit: (item: MediaLibraryItem) => void;
  readonly onReference: (item: MediaLibraryItem) => void;
  readonly onDelete: (item: MediaLibraryItem) => void;
  readonly onCancel: (jobId: string) => void;
  readonly onRetry: (jobId: string) => void;
  readonly onDismiss: (jobId: string) => void;
}

type Cell =
  | { readonly kind: "job"; readonly job: MediaPendingJob; readonly order: number }
  | { readonly kind: "item"; readonly item: MediaLibraryItem; readonly order: number };

const MIN_COLUMN = 232;
const MAX_COLUMNS = 6;
const MAX_STAGGER_INDEX = 8;
const STAGGER_STEP_MS = 28;
/** Room kept between the last gallery row and the floating prompt dock. */
const DOCK_GAP = 12;


const SKELETON_COLS = [["4 / 5", "1 / 1"], ["3 / 2", "1 / 1"], ["16 / 9", "2 / 3"]] as const;

// Track already-seen tile IDs and decoded URLs so masonry column reflows (resize, pending job insert,
// opening Providers panel) never replay entrance stagger or flash settled tiles back to loading.
const seenTileIds = new Set<string>();
const decodedMediaSrcs = new Set<string>();

// Running and failed cards load apart from the gallery (MediaPendingTile.tsx): they appear only after Generate.
type PendingTileComponent = typeof import("./MediaPendingTile.tsx").MediaPendingTile;
let loadedPendingTile: PendingTileComponent | null = null;
let pendingTileLoad: Promise<PendingTileComponent> | null = null;
const pendingTileListeners = new Set<() => void>();
function subscribePendingTile(listener: () => void): () => void {
  pendingTileListeners.add(listener);
  return () => {
    pendingTileListeners.delete(listener);
  };
}
/** Starts loading the running and failed cards (prompt focus, a listed job); a failed chunk load says so once. */
export function preloadMediaPendingTile(): void {
  if (loadedPendingTile !== null || pendingTileLoad !== null) return;
  pendingTileLoad = import("./MediaPendingTile.tsx").then(
    (m) => {
      loadedPendingTile = m.MediaPendingTile;
      for (const listener of [...pendingTileListeners]) listener();
      return m.MediaPendingTile;
    },
    (error: unknown) => {
      // The next preload tries again.
      pendingTileLoad = null;
      toastManager.add({ type: "error", title: webT("app.chunkLoadFailed") });
      throw error;
    },
  );
  pendingTileLoad.catch(() => undefined);
}

function rememberBounded(set: Set<string>, value: string): void {
  if (set.size > 2000) set.clear();
  set.add(value);
}

function cellAspect(cell: Cell): number {
  return cell.kind === "job"
    ? mediaAspect(cell.job.aspectRatio)
    : mediaAspect(cell.item.aspectRatio, cell.item.width, cell.item.height);
}

export function MediaGallery({
  items,
  pending,
  actions,
  picking,
  newestId,
  onReachEnd,
}: {
  readonly items: ReadonlyArray<MediaLibraryItem>;
  readonly pending: ReadonlyArray<MediaPendingJob>;
  readonly actions: MediaGalleryActions;
  /** "Use as reference" pick mode: a click adds the image instead of opening it. */
  readonly picking: boolean;
  readonly newestId: string | null;
  readonly onReachEnd: () => void;
}) {
  const t = useWebT();
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  const [dock, setDock] = useState<{ readonly clearance: number; readonly extra: number }>({ clearance: 0, extra: 0 });
  const sentinel = useRef<HTMLDivElement | null>(null);
  const reachEnd = useStableCallback(onReachEnd);

  // ratchet-allow react-effect-hooks -- the column count follows the canvas width, and the bottom room follows the floating prompt dock's height (shared resize observer).
  useEffect(() => {
    if (!root) return;
    const stopWidth = observeResize(root, (entries) => {
      const next = Math.round(entries.at(-1)?.contentRect.width ?? 0);
      setWidth((prev) => (prev === next ? prev : next));
    });
    // The dock (lane U's prompt bar) floats over the canvas bottom. Keep the last row reachable above it: the room it
    // needs is its height, its bottom offset and a gap; the canvas already reserves part of that as padding.
    const dockNode = root.closest(".ms-stage")?.querySelector(".ms-dock") ?? null;
    const canvas = root.closest(".ms-canvas");
    const stopDock = dockNode
      ? observeResize(dockNode, () => {
          const bottom = Number.parseFloat(getComputedStyle(dockNode).bottom) || 0;
          const clearance = Math.ceil(dockNode.getBoundingClientRect().height + bottom + DOCK_GAP);
          const reserved = canvas ? Number.parseFloat(getComputedStyle(canvas).paddingBottom) || 0 : 0;
          const extra = Math.max(0, clearance - reserved);
          setDock((prev) => (prev.clearance === clearance && prev.extra === extra ? prev : { clearance, extra }));
        })
      : null;
    return () => {
      stopWidth();
      stopDock?.();
    };
  }, [root]);

  // ratchet-allow react-effect-hooks -- loads the next page when the end of the grid scrolls into view.
  useEffect(() => {
    const node = sentinel.current;
    if (!node) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) reachEnd();
    }, { rootMargin: "600px 0px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [root, reachEnd]);

  const columns = Math.max(1, Math.min(MAX_COLUMNS, Math.floor((width + 8) / (MIN_COLUMN + 8)) || 1));
  const cells: Cell[] = [
    ...pending.map((job, idx) => ({ kind: "job" as const, job, order: idx })),
    ...items.map((item, idx) => ({ kind: "item" as const, item, order: pending.length + idx })),
  ];
  const laid = balanceMasonryColumns(cells, columns, cellAspect);
  const running = pending.filter((job) => job.status === "running").length;
  const PendingTile = useSyncExternalStore(subscribePendingTile, () => loadedPendingTile, () => null);
  // Like lazy(): a listed job starts loading its card (usually already here, preloaded on prompt focus).
  if (pending.length > 0 && PendingTile === null) preloadMediaPendingTile();
  const rootStyle = {
    paddingBottom: dock.extra > 0 ? dock.extra : undefined,
    "--ms-dock-clearance": dock.clearance > 0 ? `${dock.clearance}px` : undefined,
  } as CSSProperties;

  return (
    <div ref={setRoot} data-media-gallery="" data-media-columns={columns} data-media-dock-clearance={dock.clearance} style={rootStyle}>
      {running >= 2 ? (
        <p className="ms-running-count" role="status" data-media-running-count={running}>
          {t("mediaGen.pending.count", { count: running })}
        </p>
      ) : null}
      <div className="ms-masonry">
        {laid.map((column, i) => (
          <div className="ms-col" key={i}>
            {column.map((cell) =>
              cell.kind === "job" ? (
                PendingTile ? (
                  <PendingTile
                    key={cell.job.id}
                    job={cell.job}
                    actions={actions}
                    firstSeen={!seenTileIds.has(cell.job.id)}
                    onSeen={() => rememberBounded(seenTileIds, cell.job.id)}
                  />
                ) : (
                  <PendingPlaceholder key={cell.job.id} job={cell.job} />
                )
              ) : (
                <MediaTile
                  key={cell.item.id}
                  item={cell.item}
                  order={cell.order}
                  actions={actions}
                  picking={picking}
                  isNew={cell.item.id === newestId}
                />
              ),
            )}
          </div>
        ))}
      </div>
      <div ref={sentinel} aria-hidden="true" style={{ height: 1 }} />
    </div>
  );
}

function MediaTile({
  item,
  order,
  actions,
  picking,
  isNew,
}: {
  readonly item: MediaLibraryItem;
  readonly order: number;
  readonly actions: MediaGalleryActions;
  readonly picking: boolean;
  readonly isNew: boolean;
}) {
  const t = useWebT();
  const [confirm, setConfirm] = useState(false);
  const [shouldEnter] = useState(() => !seenTileIds.has(item.id));
  const isVideo = item.kind === "video";
  // A grid tile never reads a video file: videos show a still card and load only when the person opens them.
  const file = useMediaItemFile(isVideo ? null : item, "thumb", { when: "near" });
  const src = file.state.kind === "ready" ? file.state.src : null;
  const [loadedSrc, setLoadedSrc] = useState<string | null>(() => (src && decodedMediaSrcs.has(src) ? src : null));
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const ready = isVideo || (src !== null && (loadedSrc === src || failedSrc === src || decodedMediaSrcs.has(src)));
  const failed = !isVideo && (file.state.kind === "failed" || (src !== null && failedSrc === src));
  const offline = !isVideo && file.state.kind === "offline";
  const aspect = mediaAspect(item.aspectRatio, item.width, item.height);
  const duration = formatMediaLengthLabel(item.durationMs, t);
  const hostedTooLarge = isVideo && isHostedMediaWeb() && exceedsHostedMediaLimit(item);
  const open = () => (picking ? actions.onReference(item) : actions.onOpen(item));
  const tileRef = useStableCallback((node: HTMLDivElement | null) => {
    if (node) {
      rememberBounded(seenTileIds, item.id);
      // A result that just arrived scrolls into view above the prompt dock (scroll-margin-bottom), if it is not there.
      if (isNew && shouldEnter && typeof node.scrollIntoView === "function") {
        requestAnimationFrame(() => node.scrollIntoView({ block: "nearest" }));
      }
    }
    return file.attach(node);
  });

  function markReady(resolvedSrc: string): void {
    rememberBounded(decodedMediaSrcs, resolvedSrc);
    if (loadedSrc !== resolvedSrc) setLoadedSrc(resolvedSrc);
  }

  function markError(resolvedSrc: string): void {
    if (failedSrc !== resolvedSrc) setFailedSrc(resolvedSrc);
  }

  const saveLabel = item.saved ? t("mediaGen.action.unsave") : t("mediaGen.action.save");
  const tileStyle = {
    aspectRatio: String(aspect),
    "--ms-stagger-delay": `${Math.min(order, MAX_STAGGER_INDEX) * STAGGER_STEP_MS}ms`,
  } as CSSProperties;

  return (
    <div
      ref={tileRef}
      className="ms-tile"
      role="button"
      tabIndex={0}
      aria-label={item.prompt || (isVideo ? t("mediaGen.kind.video") : t("mediaGen.kind.image"))}
      data-media-tile={item.id}
      data-media-kind={item.kind}
      data-media-file={isVideo ? "still" : file.state.kind}
      data-transparent={item.transparentBackground === true ? "" : undefined}
      data-ms-enter={shouldEnter ? "" : undefined}
      data-picking={picking ? "" : undefined}
      data-new={isNew ? "" : undefined}
      style={tileStyle}
      onClick={open}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || isImeComposingEvent(e)) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          open();
        }
      }}
    >
      {isVideo ? (
        <div className="ms-tile-still" data-media-still="" aria-hidden="true">
          <span className="ms-still-play">
            <PlayIcon className="size-4" />
          </span>
        </div>
      ) : (
        <MediaRevealFrame
          phase={ready && !failed && !offline ? "ready" : "loading"}
          className="ms-reveal-fill"
          style={{ aspectRatio: String(aspect) }}
        >
          {src === null || failed ? null : (
            <img
              ref={(node) => {
                if (node && node.complete && node.naturalWidth > 0) markReady(src);
              }}
              className="ms-tile-media"
              src={src}
              alt=""
              loading="lazy"
              decoding="async"
              draggable={false}
              onLoad={() => markReady(src)}
              onError={() => markError(src)}
            />
          )}
        </MediaRevealFrame>
      )}
      {failed || offline ? (
        <div className="ms-tile-state" data-media-tile-state={failed ? "failed" : "offline"} role="status">
          <span className="ms-tile-state-text">
            <AlertSmallIcon className="size-3.5" />
            {failed ? t("mediaGen.tile.failed") : t("mediaGen.tile.offline")}
          </span>
          {failed ? (
            <button
              type="button"
              className="ms-chip-btn"
              data-media-action="retry-preview"
              onClick={(e) => {
                e.stopPropagation();
                setFailedSrc(null);
                file.retry();
              }}
            >
              <RerollIcon className="size-3.5" />
              <span className="ms-chip-label">{t("mediaGen.action.retry")}</span>
            </button>
          ) : null}
        </div>
      ) : null}
      {isVideo ? (
        <span className="ms-tile-badge" data-corner="bottom" data-media-video-badge="">
          {duration}
          {hostedTooLarge ? <span className="ms-tile-badge-size">{formatBytes(item.sizeBytes)}</span> : null}
        </span>
      ) : null}
      {item.saved ? (
        <span className="ms-tile-badge" data-corner="top" aria-label={t("mediaGen.filter.saved")}>
          <StarIcon className="size-3" filled />
        </span>
      ) : null}
      {picking ? null : (
        <div className="ms-tile-veil">
          <div className="ms-tile-actions" data-corner="top" onClick={(e) => e.stopPropagation()}>
            <HintButton
              type="button"
              className="ms-chip-btn"
              aria-pressed={item.saved}
              aria-label={saveLabel}
              hint={saveLabel}
              data-media-action="save"
              onClick={() => actions.onToggleSaved(item)}
            >
              <StarIcon className="size-3.5" filled={item.saved} />
            </HintButton>
            {hostedTooLarge ? null : (
              <HintButton
                type="button"
                className="ms-chip-btn"
                aria-label={t("mediaGen.action.download")}
                hint={t("mediaGen.action.download")}
                data-media-action="download"
                onClick={() => void downloadMediaItemFile(item).catch(() => undefined)}
              >
                <DownloadIcon className="size-3.5" />
              </HintButton>
            )}
          </div>
          <div className="ms-tile-actions" data-corner="bottom" onClick={(e) => e.stopPropagation()}>
            {isVideo ? null : (
              <>
                <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.reference")} hint={t("mediaGen.action.reference")} data-media-action="reference" onClick={() => actions.onReference(item)}>
                  <ReferenceIcon className="size-3.5" />
                </HintButton>
                <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.edit")} hint={t("mediaGen.action.edit")} data-media-action="edit" onClick={() => actions.onEdit(item)}>
                  <EditPencilIcon className="size-3.5" />
                </HintButton>
              </>
            )}
            {confirm ? (
              <button type="button" className="ms-chip-btn" data-media-action="delete-confirm" onClick={() => actions.onDelete(item)} onBlur={() => setConfirm(false)} autoFocus>
                <TrashIcon className="size-3.5" />
                <span className="ms-chip-label">{t("mediaGen.action.deleteConfirm")}</span>
              </button>
            ) : (
              <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.delete")} hint={t("mediaGen.action.delete")} data-media-action="delete" onClick={() => setConfirm(true)}>
                <TrashIcon className="size-3.5" />
              </HintButton>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

/** A job's card while MediaPendingTile.tsx loads: the same box and loading surface, no text yet. */
function PendingPlaceholder({ job }: { readonly job: MediaPendingJob }) {
  const t = useWebT();
  const aspect = String(mediaAspect(job.aspectRatio));
  return (
    <div
      className="ms-tile-pending"
      data-media-pending={job.id}
      data-media-pending-placeholder=""
      role="status"
      aria-label={job.status === "running" ? t("mediaGen.pending.running") : t("mediaGen.pending.failed")}
      style={{ aspectRatio: aspect }}
    >
      <div className="ms-pending-bg" aria-hidden="true">
        <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: aspect }} />
      </div>
    </div>
  );
}

/** Masonry-shaped loading skeleton delayed via microMotion.css so fast switches never flash. */
export function MediaGallerySkeleton() {
  const t = useWebT();
  return (
    <div className="ms-masonry" role="status" aria-label={t("mediaGen.library.loading")} data-media-skeleton="" data-goat-skeleton-delay="">
      {SKELETON_COLS.map((aspects, col) => (
        <div className="ms-col" key={col}>
          {aspects.map((aspect, row) => (
            <div key={row} className="ms-tile-skeleton" style={{ aspectRatio: aspect }} aria-hidden="true">
              <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: aspect }} />
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

export function MediaGalleryEmpty({
  onStarter,
  filtered,
  onShowAll,
}: {
  readonly onStarter: (prompt: string) => void;
  readonly filtered: boolean;
  readonly onShowAll?: (() => void) | undefined;
}) {
  const t = useWebT();
  const starters = [t("mediaGen.empty.starter1"), t("mediaGen.empty.starter2"), t("mediaGen.empty.starter3")];
  return (
    <div className="ms-empty" data-media-empty="" data-goat-view-enter="">
      <EmptyState
        icon={<GalleryIcon className="size-6" />}
        title={filtered ? t("mediaGen.empty.filtered") : t("mediaGen.empty.title")}
        description={filtered ? t("mediaGen.empty.filteredSubtitle") : t("mediaGen.empty.subtitle")}
        wide
      >
        {filtered ? (
          onShowAll ? (
            <button type="button" className="ms-pill" data-media-show-all="" onClick={onShowAll}>
              {t("mediaGen.empty.showAll")}
            </button>
          ) : null
        ) : (
          <div className="ms-starters">
            {starters.map((prompt) => (
              <button key={prompt} type="button" className="ms-pill" data-media-starter="" onClick={() => onStarter(prompt)}>
                {prompt}
              </button>
            ))}
          </div>
        )}
      </EmptyState>
    </div>
  );
}
