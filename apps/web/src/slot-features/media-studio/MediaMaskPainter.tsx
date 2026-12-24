// Media Studio mask painter: brush over the source image; painted areas become the transparent (editable) part of the
// exported mask PNG at the image's own pixel size. Shown only while painting.
import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useWebT } from "../../i18n/index.ts";
import { useStableCallback } from "../../lib/useLatest.ts";

interface Stroke {
  readonly size: number;
  readonly points: ReadonlyArray<readonly [number, number]>;
}

const BRUSHES = [
  { size: 24, dot: "sm", labelKey: "mediaGen.mask.brushSmall", shortKey: "mediaGen.mask.brushSmallShort" },
  { size: 48, dot: "md", labelKey: "mediaGen.mask.brushMedium", shortKey: "mediaGen.mask.brushMediumShort" },
  { size: 96, dot: "lg", labelKey: "mediaGen.mask.brushLarge", shortKey: "mediaGen.mask.brushLargeShort" },
] as const;

function drawStrokes(ctx: CanvasRenderingContext2D, strokes: ReadonlyArray<Stroke>, scale: number): void {
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  for (const stroke of strokes) {
    const first = stroke.points[0];
    if (!first) continue;
    ctx.lineWidth = stroke.size * scale;
    ctx.beginPath();
    ctx.moveTo(first[0] * scale, first[1] * scale);
    for (const [x, y] of stroke.points.slice(1)) ctx.lineTo(x * scale, y * scale);
    if (stroke.points.length === 1) ctx.lineTo(first[0] * scale + 0.01, first[1] * scale);
    ctx.stroke();
  }
}

export function MediaMaskPainter({
  src,
  onCancel,
  onDone,
}: {
  readonly src: string;
  readonly onCancel: () => void;
  readonly onDone: (mask: Blob) => void;
}) {
  const t = useWebT();
  const canvas = useRef<HTMLCanvasElement | null>(null);
  const [natural, setNatural] = useState<{ readonly w: number; readonly h: number } | null>(null);
  const [strokes, setStrokes] = useState<ReadonlyArray<Stroke>>([]);
  const [brush, setBrush] = useState<number>(BRUSHES[1].size);
  const drawing = useRef<Stroke | null>(null);

  function point(event: React.PointerEvent<HTMLCanvasElement>): [number, number] {
    const rect = event.currentTarget.getBoundingClientRect();
    const scale = natural ? natural.w / rect.width : 1;
    return [(event.clientX - rect.left) * scale, (event.clientY - rect.top) * scale];
  }

  function repaint(list: ReadonlyArray<Stroke>) {
    const node = canvas.current;
    const ctx = node?.getContext("2d");
    if (!node || !ctx) return;
    ctx.clearRect(0, 0, node.width, node.height);
    ctx.strokeStyle = "rgb(255 255 255 / 55%)";
    drawStrokes(ctx, list, 1);
  }

  function undoStroke() {
    setStrokes((current) => {
      if (current.length === 0) return current;
      const next = current.slice(0, -1);
      repaint(next);
      return next;
    });
  }

  function exportMask() {
    if (!natural) return;
    const out = document.createElement("canvas");
    out.width = natural.w;
    out.height = natural.h;
    const ctx = out.getContext("2d");
    if (!ctx) return;
    ctx.fillStyle = "rgb(0 0 0)";
    ctx.fillRect(0, 0, natural.w, natural.h);
    ctx.globalCompositeOperation = "destination-out";
    ctx.strokeStyle = "rgb(0 0 0)";
    drawStrokes(ctx, strokes, 1);
    out.toBlob((blob) => {
      if (blob) onDone(blob);
    }, "image/png");
  }

  const stableCancel = useStableCallback(onCancel);
  const stableUndo = useStableCallback(undoStroke);
  const attachMaskDialog = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    node.focus();
    function onKey(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing) return;
      const target = event.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        stableCancel();
      } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "z" && !event.shiftKey) {
        event.preventDefault();
        stableUndo();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      if (previous && previous.isConnected) previous.focus();
    };
  });

  return createPortal(
    <div
      ref={attachMaskDialog}
      tabIndex={-1}
      className="ms-mask"
      role="dialog"
      aria-modal="true"
      aria-label={t("mediaGen.studio.mask")}
      data-media-mask-painter=""
    >
      <div className="ms-mask-stage">
        <img
          src={src}
          alt=""
          draggable={false}
          onLoad={(e) => setNatural({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })}
        />
        {natural ? (
          <canvas
            ref={canvas}
            width={natural.w}
            height={natural.h}
            style={{ height: "100%", width: "100%" }}
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              drawing.current = { size: brush, points: [point(e)] };
              repaint([...strokes, drawing.current]);
            }}
            onPointerMove={(e) => {
              const current = drawing.current;
              if (!current) return;
              drawing.current = { ...current, points: [...current.points, point(e)] };
              repaint([...strokes, drawing.current]);
            }}
            onPointerUp={() => {
              const done = drawing.current;
              drawing.current = null;
              if (done) setStrokes((list) => [...list, done]);
            }}
          />
        ) : null}
      </div>
      <div className="ms-mask-bar">
        <div className="goat2-segmented" data-fill="" role="radiogroup" aria-label={t("mediaGen.mask.brush")}>
          {BRUSHES.map((entry) => (
            <button
              key={entry.size}
              type="button"
              role="radio"
              aria-checked={brush === entry.size}
              aria-label={t(entry.labelKey)}
              className="goat2-segment"
              onClick={() => setBrush(entry.size)}
            >
              <span className="ms-mask-dot" data-size={entry.dot} aria-hidden="true" />
              <span>{t(entry.shortKey)}</span>
            </button>
          ))}
        </div>
        <button type="button" className="ms-lb-round ms-mask-btn" onClick={undoStroke} disabled={strokes.length === 0}>
          {t("mediaGen.mask.undo")}
        </button>
        <button type="button" className="ms-lb-round ms-mask-btn" onClick={onCancel}>
          {t("mediaGen.mask.cancel")}
        </button>
        <button type="button" className="ms-generate" onClick={exportMask} disabled={strokes.length === 0} data-media-mask-done="">
          {t("mediaGen.mask.done")}
        </button>
      </div>
    </div>,
    document.body,
  );
}
