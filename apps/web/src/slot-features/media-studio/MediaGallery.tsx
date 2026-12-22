// Media Studio gallery: every library item edge to edge in balanced, aspect-preserving columns. Actions show on hover or
// focus only; generations in flight lead the grid as skeletons in their requested shape, with elapsed time and Cancel.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { observeResize } from "../../uiHelpersEntry.ts";
import { useStableCallback } from "../../lib/useLatest.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import {
  balanceMasonryColumns,
  classifyMediaGenerationError,
  formatMediaDuration,
  mediaAspect,
  type MediaGenerationErrorKind,
  type MediaLibraryItem,
  type MediaPendingJob,
} from "@goat2/client";
import { redactDiagnosticText } from "@goat2/secret-redaction";
import { useWebT } from "../../i18n/index.ts";
import type { WebTranslationKey } from "../../i18n/index.ts";
import { useMediaCapabilities } from "../../media-gen/capabilitiesStore.ts";
import {
  AlertSmallIcon,
  CloseSmallIcon,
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
import { sanitizeMediaErrorMessage } from "../../media-gen/studio.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  downloadMediaItemFile,
  exceedsHostedMediaLimit,
  isHostedMediaWeb,
  useMediaItemFile,
} from "../../media-gen/useMediaFileSrc.ts";
import { formatBytes } from "../../lib/formatBytes.ts";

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

const ERROR_KIND_KEYS: Readonly<Record<MediaGenerationErrorKind, WebTranslationKey>> = {
  missing_key: "mediaGen.error.missingKey",
  auth: "mediaGen.error.auth",
  rate_limit: "mediaGen.error.rateLimit",
  safety: "mediaGen.error.safety",
  timeout: "mediaGen.error.timeout",
  network: "mediaGen.error.network",
  upstream: "mediaGen.error.upstream",
};

const SKELETON_COLS = [["4 / 5", "1 / 1"], ["3 / 2", "1 / 1"], ["16 / 9", "2 / 3"]] as const;

// Track already-seen tile IDs and decoded URLs so masonry column reflows (resize, pending job insert,
// opening Providers panel) never replay entrance stagger or flash settled tiles back to loading.
const seenTileIds = new Set<string>();
const decodedMediaSrcs = new Set<string>();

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
                <PendingTile key={cell.job.id} job={cell.job} actions={actions} />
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
  const duration = formatMediaDuration(item.durationMs);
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
          <PlayIcon className="size-2.5" />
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

function useElapsedSeconds(startedAtMs: number, running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  // ratchet-allow react-effect-hooks -- a running generation's elapsed-time label ticks once a second.
  useEffect(() => {
    if (!running) return;
    // Ticks only while the page shows, and catches up at once when it shows again.
    return visibleInterval(() => setNow(Date.now()), 1000);
  }, [running]);
  return Math.max(0, Math.floor((now - startedAtMs) / 1000));
}

function PendingTile({ job, actions }: { readonly job: MediaPendingJob; readonly actions: MediaGalleryActions }) {
  const t = useWebT();
  const [shouldEnter] = useState(() => !seenTileIds.has(job.id));
  const running = job.status === "running";
  const seconds = useElapsedSeconds(job.startedAtMs, running);
  const elapsed = seconds >= 60 ? `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}` : `${seconds}s`;
  const caps = useMediaCapabilities();
  const aspect = String(mediaAspect(job.aspectRatio));
  // One quiet line of what was asked for: model, shape, resolution, quality.
  const args = job.request.args as { readonly provider?: string; readonly model?: string; readonly resolution?: string | null; readonly quality?: string | null };
  const modelName =
    caps.data?.models.find((m) => m.modelId === args.model && (!args.provider || m.provider === args.provider))?.displayName ?? args.model ?? "";
  const quality = args.quality ? args.quality.charAt(0).toUpperCase() + args.quality.slice(1) : null;
  const optionsLine = [modelName, job.aspectRatio, args.resolution, quality].filter((part) => typeof part === "string" && part !== "").join(" · ");
  // A failed job says its cause in one plain sentence first; the provider's own words wait behind Details.
  const errorKind = running ? null : (job.errorKind ?? classifyMediaGenerationError(job.error));
  const failedSentence = running
    ? ""
    : errorKind
      ? t(ERROR_KIND_KEYS[errorKind])
      : sanitizeMediaErrorMessage(job.error, t("mediaGen.card.failed"), t);
  const rawDetail = running || !job.error ? "" : redactDiagnosticText(job.error.trim());
  const technicalDetail = rawDetail && rawDetail !== failedSentence ? (rawDetail.length > 400 ? rawDetail.slice(0, 397) + "…" : rawDetail) : "";

  return (
    <div
      ref={(node) => {
        if (node) rememberBounded(seenTileIds, job.id);
      }}
      className="ms-tile-pending"
      data-media-pending={job.id}
      data-ms-enter={shouldEnter ? "" : undefined}
      data-failed={running ? undefined : ""}
      role="status"
      aria-label={running ? t("mediaGen.pending.running") : t("mediaGen.pending.failed")}
      style={{ aspectRatio: aspect }}
    >
      {running ? (
        <div className="ms-pending-bg" aria-hidden="true">
          <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: aspect }} />
        </div>
      ) : null}
      <div className="ms-tile-actions" data-corner="top">
        {running ? (
          <HintButton type="button" className="ms-chip-btn" data-media-action="cancel" aria-label={t("mediaGen.pending.cancel")} hint={t("mediaGen.pending.cancel")} onClick={() => actions.onCancel(job.id)}>
            <CloseSmallIcon className="size-3.5" />
          </HintButton>
        ) : (
          <>
            <button type="button" className="ms-chip-btn" data-media-action="retry" onClick={() => actions.onRetry(job.id)}>
              <RerollIcon className="size-3.5" />
              <span className="ms-chip-label">{t("mediaGen.action.retry")}</span>
            </button>
            <HintButton type="button" className="ms-chip-btn" data-media-action="dismiss" aria-label={t("mediaGen.pending.dismiss")} hint={t("mediaGen.pending.dismiss")} onClick={() => actions.onDismiss(job.id)}>
              <CloseSmallIcon className="size-3.5" />
            </HintButton>
          </>
        )}
      </div>
      <div className="ms-pending-meta">
        {running ? (
          <div className="ms-pending-head">
            <span className="ms-pending-status">{t("mediaGen.pending.running")}</span>
            <span className="ms-pending-time" data-media-elapsed="">{elapsed}</span>
          </div>
        ) : (
          <span className="ms-notice" style={{ color: "var(--fg-primary)" }}>
            <AlertSmallIcon className="size-3.5" />
            {t("mediaGen.pending.failed")}
          </span>
        )}
        {running ? (
          <>
            <span className="ms-pending-prompt">{job.prompt}</span>
            {optionsLine ? <span className="ms-pending-options" data-media-pending-options="">{optionsLine}</span> : null}
          </>
        ) : (
          <>
            <span className="ms-failed-text" data-media-failed-kind={errorKind ?? undefined}>{failedSentence}</span>
            {technicalDetail ? (
              <details className="ms-failed-details" data-media-failed-detail="">
                <summary>{t("mediaGen.pending.details")}</summary>
                <span>{technicalDetail}</span>
              </details>
            ) : null}
          </>
        )}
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
      <span className="ms-empty-mark">
        <GalleryIcon className="size-6" />
      </span>
      <p className="ms-empty-title">{filtered ? t("mediaGen.empty.filtered") : t("mediaGen.empty.title")}</p>
      <p className="ms-empty-sub">
        {filtered ? t("mediaGen.empty.filteredSubtitle") : t("mediaGen.empty.subtitle")}
      </p>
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
    </div>
  );
}
