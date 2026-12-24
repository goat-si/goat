// Media Studio lightbox: one item at full resolution on a dark stage (fit, click to zoom 1:1; native video controls),
// ←/→ between items with directional crossfade, Esc to close with smooth exit + focus return, Before/After for edits
// whose source is in the library, and the inspector beside it.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { mediaAspect, type MediaLibraryItem } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { formatBytes } from "../lib/formatBytes.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { isDocumentReducedMotion } from "../motion/index.ts";
import { AlertSmallIcon, ChevronLeftIcon, ChevronRightIcon, CloseSmallIcon, PlayIcon, RerollIcon } from "./icons.tsx";
import { MediaInspector, type MediaInspectorActions } from "./MediaInspector.tsx";
import { formatMediaLengthLabel } from "./mediaLabels.ts";
import { useMediaItemFile } from "./useMediaFileSrc.ts";

const LIGHTBOX_EXIT_MS = 135;

interface LightboxSnapshot {
  readonly activeId: string | null;
  readonly item: MediaLibraryItem | null;
  readonly index: number;
  readonly total: number;
  readonly closing: boolean;
  readonly dir: "none" | "prev" | "next";
}

function restoreTileFocus(itemId: string | null, fallback: HTMLElement | null): void {
  if (itemId) {
    const tile = document.querySelector(`[data-media-tile="${CSS.escape(itemId)}"]`) as HTMLElement | null;
    if (tile) {
      // Back in the grid, the tile sits above the floating prompt dock (its scroll-margin-bottom keeps the room).
      tile.focus({ preventScroll: true });
      if (typeof tile.scrollIntoView === "function") tile.scrollIntoView({ block: "nearest" });
      return;
    }
  }
  if (fallback && fallback.isConnected) fallback.focus();
}

export function MediaLightbox({
  items,
  activeId,
  onNavigate,
  onClose,
  findItem,
  actions,
}: {
  readonly items: ReadonlyArray<MediaLibraryItem>;
  readonly activeId: string | null;
  readonly onNavigate: (id: string) => void;
  readonly onClose: () => void;
  readonly findItem: (id: string) => MediaLibraryItem | undefined;
  readonly actions: MediaInspectorActions;
}) {
  const t = useWebT();
  const liveIndex = activeId ? items.findIndex((entry) => entry.id === activeId) : -1;
  const liveItem = activeId ? (liveIndex >= 0 ? items[liveIndex] : findItem(activeId)) ?? null : null;

  const [snapshot, setSnapshot] = useState<LightboxSnapshot>(() => ({
    activeId,
    item: liveItem,
    index: liveIndex,
    total: items.length,
    closing: false,
    dir: "none",
  }));

  // Derive open / navigate / close transitions synchronously during render (same pattern as DisclosureFold; zero extra effects).
  if (activeId !== null && liveItem !== null) {
    if (snapshot.activeId !== activeId || snapshot.closing || snapshot.item !== liveItem) {
      const dir: "none" | "prev" | "next" =
        snapshot.activeId === null || snapshot.closing || snapshot.activeId === activeId
          ? "none"
          : liveIndex >= 0 && snapshot.index >= 0 && liveIndex !== snapshot.index
            ? liveIndex > snapshot.index
              ? "next"
              : "prev"
            : "none";
      setSnapshot({
        activeId,
        item: liveItem,
        index: liveIndex,
        total: items.length,
        closing: false,
        dir,
      });
    }
  } else if (snapshot.activeId !== null && !snapshot.closing) {
    if (isDocumentReducedMotion()) {
      setSnapshot({ activeId: null, item: null, index: -1, total: items.length, closing: false, dir: "none" });
    } else {
      setSnapshot((cur) => ({ ...cur, closing: true }));
    }
  }

  const isOpen = activeId !== null && liveItem !== null;
  const isClosing = !isOpen && snapshot.closing && snapshot.item !== null;
  const displayId = isOpen ? activeId : snapshot.activeId;
  const item = isOpen ? liveItem : isClosing ? snapshot.item : null;
  const index = isOpen ? liveIndex : snapshot.index;
  const total = isOpen ? items.length : snapshot.total;
  const prev = isOpen && index > 0 ? items[index - 1] : undefined;
  const next = isOpen && index >= 0 && index < items.length - 1 ? items[index + 1] : undefined;
  const source = item?.sourceItemId ? findItem(item.sourceItemId) : undefined;
  const [zoom, setZoom] = useState<{ readonly id: string; readonly on: boolean }>({ id: displayId ?? "", on: false });
  const [showBefore, setShowBefore] = useState<{ readonly id: string; readonly on: boolean }>({ id: displayId ?? "", on: false });
  const zoomed = displayId !== null && zoom.id === displayId && zoom.on;
  const before = displayId !== null && showBefore.id === displayId && showBefore.on && source !== undefined;
  const shown = before ? source : item;
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const lastOpenedIdRef = useRef<string | null>(null);
  const wasOpenRef = useRef(false);

  // ratchet-allow react-effect-hooks -- the lightbox owns window keys (arrows, Escape), focus restoration, and its 135ms exit timer.
  useEffect(() => {
    if (isOpen) {
      if (!wasOpenRef.current) {
        previousFocusRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        dialogRef.current?.focus();
      }
      lastOpenedIdRef.current = activeId;
      wasOpenRef.current = true;
      function onKey(event: KeyboardEvent) {
        if (event.defaultPrevented || event.isComposing) return;
        const target = event.target as HTMLElement | null;
        if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)) return;
        if (event.key === "Escape") {
          event.preventDefault();
          onClose();
        } else if (event.key === "ArrowLeft" && prev) {
          event.preventDefault();
          onNavigate(prev.id);
        } else if (event.key === "ArrowRight" && next) {
          event.preventDefault();
          onNavigate(next.id);
        }
      }
      window.addEventListener("keydown", onKey);
      return () => window.removeEventListener("keydown", onKey);
    }

    if (wasOpenRef.current) {
      wasOpenRef.current = false;
      const fallback = previousFocusRef.current;
      const focusTargetId = lastOpenedIdRef.current ?? snapshot.activeId;
      previousFocusRef.current = null;
      lastOpenedIdRef.current = null;
      restoreTileFocus(focusTargetId, fallback);
    }

    if (!isClosing) return;
    const timer = window.setTimeout(() => {
      setSnapshot((cur) =>
        cur.closing ? { activeId: null, item: null, index: -1, total: cur.total, closing: false, dir: "none" } : cur,
      );
    }, LIGHTBOX_EXIT_MS);
    return () => window.clearTimeout(timer);
  }, [activeId, isOpen, isClosing, onClose, onNavigate, prev, next, snapshot.activeId]);

  if (!item || !shown) return null;
  const position = index >= 0 && total > 0 ? t("mediaGen.lightbox.position", { index: index + 1, total }) : "";

  const attachDialog = (node: HTMLDivElement | null) => {
    dialogRef.current = node;
    if (!node) return;
    if (isClosing) node.setAttribute("inert", "");
    else node.removeAttribute("inert");
  };

  return createPortal(
    <div
      ref={attachDialog}
      tabIndex={-1}
      className="ms-lightbox"
      role={isOpen ? "dialog" : undefined}
      aria-modal={isOpen ? "true" : undefined}
      aria-hidden={isClosing ? true : undefined}
      aria-label={isOpen ? t("mediaGen.lightbox.aria") : undefined}
      data-media-lightbox={isOpen ? item.id : undefined}
      data-media-lightbox-closing={isClosing ? item.id : undefined}
      data-state={isClosing ? "closing" : "open"}
      onAnimationEnd={(e) => {
        if (isClosing && e.target === e.currentTarget) {
          setSnapshot((cur) =>
            cur.closing ? { activeId: null, item: null, index: -1, total: cur.total, closing: false, dir: "none" } : cur,
          );
        }
      }}
    >
      <div
        className="ms-lb-stage"
        data-zoomed={zoomed ? "" : undefined}
        onClick={(e) => {
          if (isOpen && e.target === e.currentTarget) onClose();
        }}
      >
        <div className="ms-lb-top">
          <button
            type="button"
            className="ms-lb-round"
            aria-label={t("mediaGen.lightbox.close")}
            onClick={onClose}
            data-media-lightbox-close=""
          >
            <CloseSmallIcon className="size-4" />
          </button>
          <span className="ms-lb-count">{position}</span>
        </div>
        {prev ? (
          <div className="ms-lb-nav" data-side="prev">
            <button
              type="button"
              className="ms-lb-round"
              aria-label={t("mediaGen.lightbox.previous")}
              onClick={() => onNavigate(prev.id)}
            >
              <ChevronLeftIcon className="size-4" />
            </button>
          </div>
        ) : null}
        {next ? (
          <div className="ms-lb-nav" data-side="next">
            <button
              type="button"
              className="ms-lb-round"
              aria-label={t("mediaGen.lightbox.next")}
              onClick={() => onNavigate(next.id)}
            >
              <ChevronRightIcon className="size-4" />
            </button>
          </div>
        ) : null}
        {shown.kind === "video" ? (
          <LightboxVideo key={shown.id} item={shown} dir={snapshot.dir} autoPlay={isOpen} />
        ) : (
          <LightboxImage
            key={shown.id}
            item={shown}
            dir={snapshot.dir}
            onToggleZoom={() => {
              if (displayId) setZoom({ id: displayId, on: !zoomed });
            }}
          />
        )}
        {source ? (
          <div className="ms-lb-compare">
            <div className="goat2-segmented" data-fill="" role="radiogroup" aria-label={t("mediaGen.lightbox.compare")}>
              <button
                type="button"
                role="radio"
                className="goat2-segment"
                aria-checked={before}
                onClick={() => {
                  if (displayId) setShowBefore({ id: displayId, on: true });
                }}
              >
                {t("mediaGen.lightbox.before")}
              </button>
              <button
                type="button"
                role="radio"
                className="goat2-segment"
                aria-checked={!before}
                onClick={() => {
                  if (displayId) setShowBefore({ id: displayId, on: false });
                }}
              >
                {t("mediaGen.lightbox.after")}
              </button>
            </div>
          </div>
        ) : null}
      </div>
      <aside className="ms-lb-side">
        <MediaInspector item={item} actions={actions} />
      </aside>
    </div>,
    document.body,
  );
}

/** The stage box: the item's recorded shape, as large as the stage allows and never past its real pixels. */
function frameStyle(item: MediaLibraryItem): CSSProperties {
  const ratio = mediaAspect(item.aspectRatio, item.width, item.height);
  return {
    "--ms-lb-ratio": String(ratio),
    "--ms-lb-w": item.width && item.width > 0 ? `${item.width}px` : "100cqw",
  } as CSSProperties;
}

/**
 * An image on the stage: the preview the grid already loaded fills the box at once, the original loads (never a
 * neighbour's) and replaces it in place only after it decoded, so nothing moves. Zoom to 1:1 waits for the original.
 */
function LightboxImage({
  item,
  dir,
  onToggleZoom,
}: {
  readonly item: MediaLibraryItem;
  readonly dir: "none" | "prev" | "next";
  readonly onToggleZoom: () => void;
}) {
  const t = useWebT();
  const thumb = useMediaItemFile(item, "thumb", { when: "mounted" });
  const full = useMediaItemFile(item, "full", { when: "mounted", priority: "high" });
  const [decoded, setDecoded] = useState<string | null>(null);
  const thumbSrc = thumb.state.kind === "ready" ? thumb.state.src : null;
  const fullSrc = full.state.kind === "ready" ? full.state.src : null;
  const showFull = fullSrc !== null && decoded === fullSrc;
  const fullFailed = full.state.kind === "failed" || full.state.kind === "offline";
  const attach = useStableCallback((node: HTMLDivElement | null) => {
    const releaseThumb = thumb.attach(node);
    const releaseFull = full.attach(node);
    return () => {
      releaseThumb?.();
      releaseFull?.();
    };
  });

  return (
    <div
      ref={attach}
      className="ms-lb-frame"
      data-lb-dir={dir}
      data-media-lb-frame=""
      data-media-lb-original={showFull ? "shown" : fullFailed ? "failed" : "loading"}
      data-transparent={item.transparentBackground === true ? "" : undefined}
      style={frameStyle(item)}
    >
      {thumbSrc && !showFull ? (
        <img
          className="ms-lb-layer"
          data-layer="preview"
          src={thumbSrc}
          alt={item.prompt}
          draggable={false}
          onError={() => thumb.onElementError(thumbSrc)}
        />
      ) : null}
      {fullSrc ? (
        <img
          className="ms-lb-layer"
          data-layer="original"
          data-shown={showFull ? "" : undefined}
          src={fullSrc}
          alt={showFull ? item.prompt : ""}
          aria-hidden={showFull ? undefined : true}
          draggable={false}
          onLoad={(event) => {
            const image = event.currentTarget;
            const done = () => setDecoded(fullSrc);
            if (typeof image.decode === "function") image.decode().then(done, done);
            else done();
          }}
          onError={() => full.onElementError(fullSrc)}
          onClick={showFull ? onToggleZoom : undefined}
        />
      ) : null}
      {!showFull && !fullFailed ? (
        <span className="ms-lb-status" role="status" data-media-lb-status="loading">
          {t("mediaGen.lightbox.loadingOriginal")}
        </span>
      ) : null}
      {fullFailed ? (
        <span className="ms-lb-status" role="status" data-media-lb-status="failed">
          <AlertSmallIcon className="size-3.5" />
          {full.state.kind === "offline" ? t("mediaGen.tile.offline") : t("mediaGen.lightbox.originalFailed")}
          {full.state.kind === "failed" ? (
            <button type="button" className="ms-lb-status-action" data-media-action="retry-original" onClick={full.retry}>
              <RerollIcon className="size-3.5" />
              {t("mediaGen.action.retry")}
            </button>
          ) : null}
        </span>
      ) : null}
    </div>
  );
}

/** A video on the stage: it loads only now, on open. Until it is ready the box shows the still card with its size. */
function LightboxVideo({
  item,
  dir,
  autoPlay,
}: {
  readonly item: MediaLibraryItem;
  readonly dir: "none" | "prev" | "next";
  readonly autoPlay: boolean;
}) {
  const t = useWebT();
  const full = useMediaItemFile(item, "full", { when: "mounted", priority: "high" });
  const attach = useStableCallback((node: HTMLDivElement | null) => full.attach(node));
  const state = full.state;
  const size = formatBytes(item.sizeBytes);
  const duration = formatMediaLengthLabel(item.durationMs, t);
  return (
    <div
      ref={attach}
      className="ms-lb-frame"
      data-lb-dir={dir}
      data-media-lb-frame=""
      data-media-lb-video={state.kind}
      style={frameStyle(item)}
    >
      {state.kind === "ready" ? (
        <video
          className="ms-lb-layer"
          data-layer="video"
          src={state.src}
          controls
          autoPlay={autoPlay}
          playsInline
          onError={() => full.onElementError(state.src)}
        />
      ) : (
        <div className="ms-tile-still ms-lb-still">
          {state.kind === "tooLarge" ? (
            <div className="ms-lb-too-large" data-media-too-large="">
              <p className="ms-lb-too-large-title">{t("mediaGen.tooLarge.title")}</p>
              <p className="ms-lb-too-large-body">{t("mediaGen.tooLarge.body", { size })}</p>
            </div>
          ) : (
            <>
              <span className="ms-still-play" aria-hidden="true">
                <PlayIcon className="size-5" />
              </span>
              <span className="ms-lb-status" role="status" data-media-lb-status={state.kind === "failed" || state.kind === "offline" ? "failed" : "loading"}>
                {state.kind === "failed" ? (
                  <>
                    <AlertSmallIcon className="size-3.5" />
                    {t("mediaGen.video.failed")}
                    <button type="button" className="ms-lb-status-action" data-media-action="retry-original" onClick={full.retry}>
                      <RerollIcon className="size-3.5" />
                      {t("mediaGen.action.retry")}
                    </button>
                  </>
                ) : state.kind === "offline" ? (
                  t("mediaGen.tile.offline")
                ) : (
                  t("mediaGen.video.loading", { size: duration ? `${duration} · ${size}` : size })
                )}
              </span>
            </>
          )}
        </div>
      )}
    </div>
  );
}
