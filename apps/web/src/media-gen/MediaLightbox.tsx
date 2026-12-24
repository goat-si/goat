// Media Studio lightbox: one item at full resolution on a dark stage (fit, click to zoom 1:1; native video controls),
// ←/→ between items with directional crossfade, Esc to close with smooth exit + focus return, Before/After for edits
// whose source is in the library, and the inspector beside it.
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { MediaLibraryItem } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { isDocumentReducedMotion } from "../motion/index.ts";
import { ChevronLeftIcon, ChevronRightIcon, CloseSmallIcon } from "./icons.tsx";
import { MediaInspector, type MediaInspectorActions } from "./MediaInspector.tsx";
import { useMediaFileSrc } from "./useMediaFileSrc.ts";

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
      tile.focus();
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
  const src = useMediaFileSrc(shown?.url);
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
        {src === null ? null : shown.kind === "video" ? (
          <video
            key={shown.id}
            className="ms-lb-media"
            data-lb-dir={snapshot.dir}
            src={src}
            controls
            autoPlay={isOpen}
            playsInline
          />
        ) : (
          <img
            key={shown.id}
            className="ms-lb-media"
            data-lb-dir={snapshot.dir}
            src={src}
            alt={shown.prompt}
            draggable={false}
            onClick={() => {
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
