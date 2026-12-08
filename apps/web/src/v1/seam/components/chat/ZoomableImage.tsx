import { useLatestRef, useStableCallback } from "../../../../lib/useLatest";
// Seam (goat2_chat_media_parity S1): lifted and adapted from GOAT 1
// apps/web/src/components/chat/ZoomableImage.tsx @98ff572b9c2.
// Provides 1x-8x cursor-anchored click zoom, Ctrl+wheel / trackpad pinch zoom,
// two-finger touch pinch zoom, drag-to-pan, keyboard shortcuts (+/-/0/Enter/Space/Arrows),
// SVG unbounded vector zoom, and imperative zoom controls for the lightbox toolbar.
// Listed in docs/PROVENANCE.md.
import { useImperativeHandle, useRef, useState, useSyncExternalStore, type Ref } from "react";
import { flushSync } from "react-dom";

import { useWebT } from "../../../../i18n/index.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";
import {
  onWindowControlsOverlayGeometryChange,
  windowControlsOverlayHeight,
} from "../../../lib/windowControlsOverlay.ts";
import { AttachmentImage } from "../media/AttachmentImage.tsx";

const MAX_ZOOM = 8;

function readViewerSize() {
  if (typeof window === "undefined") return { width: 1024, height: 768 };
  return { width: window.innerWidth, height: window.innerHeight - windowControlsOverlayHeight() };
}

let cachedViewerSize: ReturnType<typeof readViewerSize> | null = null;

function getViewerSize() {
  const next = readViewerSize();
  if (next.width !== cachedViewerSize?.width || next.height !== cachedViewerSize?.height) {
    cachedViewerSize = next;
  }
  return cachedViewerSize;
}

function subscribeViewerSize(onChange: () => void) {
  if (typeof window === "undefined") return () => {};
  window.addEventListener("resize", onChange);
  const stopOverlayListener = onWindowControlsOverlayGeometryChange(onChange);
  return () => {
    window.removeEventListener("resize", onChange);
    stopOverlayListener();
  };
}

export interface ZoomableImageHandle {
  readonly pan: (key: string) => boolean;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly resetZoom: () => void;
  readonly toggleZoom: () => void;
  readonly getZoom: () => number;
}

export function ZoomableImage({
  src,
  name,
  mimeType,
  onError,
  onZoomChange,
  onDimensionsChange,
  ref,
}: {
  readonly src: string;
  readonly name: string;
  readonly mimeType?: string | undefined;
  readonly onError: () => void;
  readonly onZoomChange?: ((zoom: number) => void) | undefined;
  readonly onDimensionsChange?: ((dims: { readonly width: number; readonly height: number }) => void) | undefined;
  readonly ref?: Ref<ZoomableImageHandle>;
}) {
  const t = useWebT();
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [naturalSize, setNaturalSize] = useState({ width: 0, height: 0 });
  const viewerSize = useSyncExternalStore(subscribeViewerSize, getViewerSize, getViewerSize);
  const [zoom, setZoom] = useState(1);
  const [zoomViewerSize, setZoomViewerSize] = useState(viewerSize);
  const onZoomChangeRef = useLatestRef(onZoomChange);
  const notifyZoomChange = useStableCallback((value: number) => onZoomChangeRef.current?.(value));
  if (zoomViewerSize !== viewerSize) {
    setZoomViewerSize(viewerSize);
    if (zoom !== 1) {
      setZoom(1);
      queueMicrotask(() => notifyZoomChange(1));
    }
  }
  const zoomRef = useLatestRef(zoom);

  const dragRef = useRef<{
    pointerId: number;
    x: number;
    y: number;
    left: number;
    top: number;
  } | null>(null);
  const touchesRef = useRef<Map<number, { x: number; y: number }>>(new Map());
  const pinchRef = useRef<{ distance: number; startZoom: number } | null>(null);
  const suppressClickRef = useRef(false);
  const [dragging, setDragging] = useState(false);

  const isSvg = mimeType === "image/svg+xml" || /\.svg(?:[?#]|$)/i.test(src);
  const maxHeight = Math.max(180, Math.min(viewerSize.height * 0.72, viewerSize.height - 190));
  const maxWidth = Math.max(240, viewerSize.width * 0.88 - (viewerSize.width >= 640 ? 96 : 16));
  const fit =
    naturalSize.width > 0 && naturalSize.height > 0
      ? Math.min(isSvg ? Infinity : 1, maxWidth / naturalSize.width, maxHeight / naturalSize.height)
      : 1;
  const width = naturalSize.width > 0 ? naturalSize.width * fit * zoom : 0;
  const height = naturalSize.height > 0 ? naturalSize.height * fit * zoom : 0;

  const changeZoom = (next: number, point?: { readonly x: number; readonly y: number }) => {
    const viewport = viewportRef.current;
    const current = zoomRef.current;
    const clamped = Math.round(Math.min(MAX_ZOOM, Math.max(1, next)) * 100) / 100;
    if (current === clamped) return;
    if (!viewport) {
      zoomRef.current = clamped;
      setZoom(clamped);
      onZoomChangeRef.current?.(clamped);
      return;
    }
    const bounds = viewport.getBoundingClientRect();
    const x = point ? point.x - bounds.left : viewport.clientWidth / 2;
    const y = point ? point.y - bounds.top : viewport.clientHeight / 2;
    const anchorX = (viewport.scrollLeft + x) / current;
    const anchorY = (viewport.scrollTop + y) / current;
    const clientX = bounds.left + x;
    const clientY = bounds.top + y;
    zoomRef.current = clamped;
    flushSync(() => setZoom(clamped));
    onZoomChangeRef.current?.(clamped);
    const resized = viewport.getBoundingClientRect();
    viewport.scrollLeft = anchorX * clamped - (clientX - resized.left);
    viewport.scrollTop = anchorY * clamped - (clientY - resized.top);
  };

  useImperativeHandle(
    ref,
    () => ({
      pan(key) {
        const viewport = viewportRef.current;
        if (!viewport || zoomRef.current <= 1) return false;
        // A vertical scrollbar alone must not swallow horizontal gallery navigation.
        if (
          (key === "ArrowLeft" || key === "ArrowRight") &&
          viewport.scrollWidth <= viewport.offsetWidth
        ) {
          return false;
        }
        switch (key) {
          case "ArrowLeft":
            viewport.scrollLeft -= 40;
            break;
          case "ArrowRight":
            viewport.scrollLeft += 40;
            break;
          case "ArrowUp":
            viewport.scrollTop -= 40;
            break;
          case "ArrowDown":
            viewport.scrollTop += 40;
            break;
          default:
            return false;
        }
        return true;
      },
      zoomIn: () => changeZoom(zoomRef.current * 1.5),
      zoomOut: () => changeZoom(zoomRef.current / 1.5),
      resetZoom: () => changeZoom(1),
      toggleZoom: () => changeZoom(zoomRef.current > 1 ? 1 : 2),
      getZoom: () => zoomRef.current,
    }),
    [],
  );

  const attachViewport = (viewport: HTMLDivElement | null) => {
    viewportRef.current = viewport;
    if (!viewport) return;
    // Trackpad pinch arrives as a ctrlKey wheel; React's onWheel is passive and cannot stop browser page zoom.
    const wheel = (event: WheelEvent) => {
      if (!event.ctrlKey || event.deltaY === 0) return;
      event.preventDefault();
      const delta =
        event.deltaY *
        (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? viewport.clientHeight : 1);
      changeZoom(zoomRef.current * Math.exp(-delta * 0.01), {
        x: event.clientX,
        y: event.clientY,
      });
    };
    viewport.addEventListener("wheel", wheel, { passive: false });
    return () => {
      viewport.removeEventListener("wheel", wheel);
      viewportRef.current = null;
    };
  };

  return (
    <div className="flex min-w-0 items-center justify-center">
      <div
        ref={attachViewport}
        role="region"
        data-zoomable-image=""
        data-zoom-level={String(zoom)}
        aria-label={t("chat.mediaZoomableAria", { name })}
        aria-description={t("chat.mediaZoomableDesc")}
        tabIndex={0}
        className="overflow-auto overscroll-contain rounded-lg bg-background/80 ring-1 ring-border/70 outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:-outline-offset-2 focus-visible:outline-ring"
        style={{
          width: width > 0 ? width : undefined,
          height: height > 0 ? height : undefined,
          maxWidth,
          maxHeight,
          cursor: zoom > 1 ? (dragging ? "grabbing" : "grab") : "zoom-in",
          touchAction: zoom > 1 ? "none" : "pan-y",
        }}
        onClick={(event) => {
          if (suppressClickRef.current || event.detail > 1) return;
          changeZoom(zoomRef.current > 1 ? 1 : 2, { x: event.clientX, y: event.clientY });
        }}
        onKeyDown={(event) => {
          if (
            event.defaultPrevented ||
            isImeComposingEvent(event) ||
            event.ctrlKey ||
            event.metaKey ||
            event.altKey
          ) {
            return;
          }
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            if (!event.repeat) changeZoom(zoomRef.current > 1 ? 1 : 2);
          } else if (event.key === "+" || event.key === "=") {
            event.preventDefault();
            changeZoom(zoomRef.current * 1.5);
          } else if (event.key === "-") {
            event.preventDefault();
            changeZoom(zoomRef.current / 1.5);
          } else if (event.key === "0") {
            event.preventDefault();
            changeZoom(1);
          }
        }}
        onPointerDown={(event) => {
          if (event.pointerType === "touch") {
            touchesRef.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
            if (touchesRef.current.size === 1) {
              suppressClickRef.current = false;
              if (zoomRef.current > 1 && !dragRef.current) {
                const viewport = event.currentTarget;
                dragRef.current = {
                  pointerId: event.pointerId,
                  x: event.clientX,
                  y: event.clientY,
                  left: viewport.scrollLeft,
                  top: viewport.scrollTop,
                };
                setDragging(true);
              }
            } else if (touchesRef.current.size === 2) {
              dragRef.current = null;
              setDragging(false);
              const pts = [...touchesRef.current.values()];
              const a = pts[0];
              const b = pts[1];
              if (a && b) {
                pinchRef.current = {
                  distance: Math.hypot(a.x - b.x, a.y - b.y),
                  startZoom: zoomRef.current,
                };
                suppressClickRef.current = true;
              }
            }
            return;
          }
          if (dragRef.current) return;
          suppressClickRef.current = false;
          if (event.pointerType !== "mouse" || event.button !== 0 || zoomRef.current <= 1) return;
          const viewport = event.currentTarget;
          const bounds = viewport.getBoundingClientRect();
          if (
            event.clientX - bounds.left >= viewport.clientWidth ||
            event.clientY - bounds.top >= viewport.clientHeight
          ) {
            return;
          }
          dragRef.current = {
            pointerId: event.pointerId,
            x: event.clientX,
            y: event.clientY,
            left: viewport.scrollLeft,
            top: viewport.scrollTop,
          };
          viewport.setPointerCapture(event.pointerId);
          setDragging(true);
        }}
        onPointerMove={(event) => {
          if (event.pointerType === "touch" && touchesRef.current.has(event.pointerId)) {
            touchesRef.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
            if (touchesRef.current.size === 2 && pinchRef.current && pinchRef.current.distance > 0) {
              const pts = [...touchesRef.current.values()];
              const a = pts[0];
              const b = pts[1];
              if (a && b) {
                const dist = Math.hypot(a.x - b.x, a.y - b.y);
                const center = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
                changeZoom(pinchRef.current.startZoom * (dist / pinchRef.current.distance), center);
              }
              return;
            }
            const touchDrag = dragRef.current;
            if (touchDrag && touchDrag.pointerId === event.pointerId && zoomRef.current > 1) {
              if (Math.hypot(event.clientX - touchDrag.x, event.clientY - touchDrag.y) > 4) {
                suppressClickRef.current = true;
              }
              event.currentTarget.scrollLeft = touchDrag.left - (event.clientX - touchDrag.x);
              event.currentTarget.scrollTop = touchDrag.top - (event.clientY - touchDrag.y);
            }
            return;
          }
          const drag = dragRef.current;
          if (!drag || drag.pointerId !== event.pointerId) return;
          if (Math.hypot(event.clientX - drag.x, event.clientY - drag.y) > 4) {
            suppressClickRef.current = true;
          }
          event.currentTarget.scrollLeft = drag.left - (event.clientX - drag.x);
          event.currentTarget.scrollTop = drag.top - (event.clientY - drag.y);
        }}
        onPointerUp={(event) => {
          if (event.pointerType === "touch") {
            touchesRef.current.delete(event.pointerId);
            if (touchesRef.current.size < 2) pinchRef.current = null;
            if (dragRef.current?.pointerId === event.pointerId) {
              dragRef.current = null;
              setDragging(false);
            }
            return;
          }
          if (dragRef.current?.pointerId !== event.pointerId) return;
          if (event.currentTarget.hasPointerCapture(event.pointerId)) {
            event.currentTarget.releasePointerCapture(event.pointerId);
          }
          dragRef.current = null;
          setDragging(false);
        }}
        onPointerCancel={(event) => {
          touchesRef.current.delete(event.pointerId);
          if (touchesRef.current.size < 2) pinchRef.current = null;
          if (dragRef.current?.pointerId === event.pointerId) {
            dragRef.current = null;
            setDragging(false);
          }
        }}
        onLostPointerCapture={(event) => {
          if (dragRef.current?.pointerId !== event.pointerId) return;
          dragRef.current = null;
          setDragging(false);
        }}
      >
        <AttachmentImage
          name={name}
          mimeType={mimeType}
          src={src}
          alt={name}
          decoding="async"
          draggable={false}
          className="block max-w-none select-none object-contain"
          style={
            naturalSize.width > 0
              ? { width, height }
              : { maxWidth, maxHeight }
          }
          onLoad={(event) => {
            const nextSize = {
              width: event.currentTarget.naturalWidth,
              height: event.currentTarget.naturalHeight,
            };
            if (nextSize.width > 0 && nextSize.height > 0) {
              setNaturalSize(nextSize);
              onDimensionsChange?.(nextSize);
            }
          }}
          onError={onError}
        />
      </div>
      <span className="sr-only" aria-live="polite">
        {t("chat.mediaZoomPercent", { percent: Math.round(zoom * 100) })}
      </span>
    </div>
  );
}
