// Media Studio lightbox: one item at full resolution on a dark stage (fit, click to zoom 1:1; native video controls),
// ←/→ between items, Esc to close, Before/After for edits whose source is in the library, the inspector beside it.
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import type { MediaLibraryItem } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { ChevronLeftIcon, ChevronRightIcon, CloseSmallIcon } from "./icons.tsx";
import { MediaInspector, type MediaInspectorActions } from "./MediaInspector.tsx";
import { useMediaFileSrc } from "./useMediaFileSrc.ts";

export function MediaLightbox({
  items,
  activeId,
  onNavigate,
  onClose,
  findItem,
  actions,
}: {
  readonly items: ReadonlyArray<MediaLibraryItem>;
  readonly activeId: string;
  readonly onNavigate: (id: string) => void;
  readonly onClose: () => void;
  readonly findItem: (id: string) => MediaLibraryItem | undefined;
  readonly actions: MediaInspectorActions;
}) {
  const t = useWebT();
  const index = items.findIndex((item) => item.id === activeId);
  const item = index >= 0 ? items[index] : findItem(activeId);
  const prev = index > 0 ? items[index - 1] : undefined;
  const next = index >= 0 && index < items.length - 1 ? items[index + 1] : undefined;
  const source = item?.sourceItemId ? findItem(item.sourceItemId) : undefined;
  const [zoom, setZoom] = useState<{ readonly id: string; readonly on: boolean }>({ id: activeId, on: false });
  const [showBefore, setShowBefore] = useState<{ readonly id: string; readonly on: boolean }>({ id: activeId, on: false });
  const zoomed = zoom.id === activeId && zoom.on;
  const before = showBefore.id === activeId && showBefore.on && source !== undefined;
  const shown = before ? source : item;
  const src = useMediaFileSrc(shown?.url);

  // ratchet-allow react-effect-hooks -- the lightbox owns the window keys (arrows, Escape) while it is open.
  useEffect(() => {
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
  }, [onClose, onNavigate, prev, next]);

  if (!item || !shown) return null;
  const position = index >= 0 ? t("mediaGen.lightbox.position", { index: index + 1, total: items.length }) : "";

  return createPortal(
    <div className="ms-lightbox" role="dialog" aria-modal="true" aria-label={t("mediaGen.lightbox.aria")} data-media-lightbox={item.id}>
      <div className="ms-lb-stage" data-zoomed={zoomed ? "" : undefined} onClick={(e) => { if (e.target === e.currentTarget) onClose(); }}>
        <div className="ms-lb-top">
          <button type="button" className="ms-lb-round" aria-label={t("mediaGen.lightbox.close")} onClick={onClose} data-media-lightbox-close="">
            <CloseSmallIcon className="size-4" />
          </button>
          <span className="ms-lb-count">{position}</span>
        </div>
        {prev ? (
          <div className="ms-lb-nav" data-side="prev">
            <button type="button" className="ms-lb-round" aria-label={t("mediaGen.lightbox.previous")} onClick={() => onNavigate(prev.id)}>
              <ChevronLeftIcon className="size-4" />
            </button>
          </div>
        ) : null}
        {next ? (
          <div className="ms-lb-nav" data-side="next">
            <button type="button" className="ms-lb-round" aria-label={t("mediaGen.lightbox.next")} onClick={() => onNavigate(next.id)}>
              <ChevronRightIcon className="size-4" />
            </button>
          </div>
        ) : null}
        {src === null ? null : shown.kind === "video" ? (
          <video key={shown.id} className="ms-lb-media" src={src} controls autoPlay playsInline />
        ) : (
          <img
            key={shown.id}
            className="ms-lb-media"
            src={src}
            alt={shown.prompt}
            draggable={false}
            onClick={() => setZoom({ id: activeId, on: !zoomed })}
          />
        )}
        {source ? (
          <div className="ms-lb-compare">
            <div className="ms-seg" role="radiogroup" aria-label={t("mediaGen.lightbox.compare")}>
              <button type="button" role="radio" className="ms-seg-btn" aria-checked={before} onClick={() => setShowBefore({ id: activeId, on: true })}>
                {t("mediaGen.lightbox.before")}
              </button>
              <button type="button" role="radio" className="ms-seg-btn" aria-checked={!before} onClick={() => setShowBefore({ id: activeId, on: false })}>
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
