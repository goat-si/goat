// The SVG and Mermaid canvas (owner 2026-12-12 polish): the drawing centered on a calm surface with an optional dot grid,
// zoom stops (artifactZoom.ts, the level of this artifact's tab), drag to pan, double-click or 0 to fit. The controls float in one quiet
// pill at the bottom right; the drawing itself is never restyled.
import { useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { artifactZooms, useArtifactZoom, type ZoomDirection } from "./artifactZoom.ts";

export function ArtifactCanvas({ label, zoomKey, children }: { readonly label: string; readonly zoomKey: string; readonly children: ReactNode }) {
  const webT = useWebT();
  const { level: zoom, resets } = useArtifactZoom(zoomKey);
  // A move belongs to the resets seen when it was made: a reset from anywhere (Cmd+0 too) puts the drawing back.
  const [moved, setMoved] = useState({ x: 0, y: 0, resets });
  const pan = moved.resets === resets ? moved : { x: 0, y: 0 };
  const [grid, setGrid] = useState(true);
  const drag = useRef<{ readonly id: number; readonly x: number; readonly y: number; readonly panX: number; readonly panY: number } | null>(null);
  const step = (direction: ZoomDirection) => artifactZooms.step(zoomKey, direction, true);
  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("[data-artifact-canvas-controls]")) return;
    drag.current = { id: event.pointerId, x: event.clientX, y: event.clientY, panX: pan.x, panY: pan.y };
    event.currentTarget.setPointerCapture?.(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const start = drag.current;
    if (!start || start.id !== event.pointerId) return;
    setMoved({ x: start.panX + event.clientX - start.x, y: start.panY + event.clientY - start.y, resets });
  };
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (drag.current?.id === event.pointerId) drag.current = null;
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.target !== event.currentTarget) return;
    if (event.key === "+" || event.key === "=") step("in");
    else if (event.key === "-" || event.key === "_") step("out");
    else if (event.key === "0") step("reset");
    else return;
    event.preventDefault();
  };
  const percent = String(Math.round(zoom * 100)) + "%";
  return (
    <div
      className="artifact-canvas"
      data-artifact-canvas=""
      data-zoom={String(zoom)}
      data-grid={grid ? "true" : "false"}
      data-panned={pan.x !== 0 || pan.y !== 0 ? "true" : "false"}
      role="group"
      aria-label={label}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onDoubleClick={(event) => { if (!(event.target as HTMLElement).closest("[data-artifact-canvas-controls]")) step("reset"); }}
      onKeyDown={onKeyDown}
    >
      <div className="artifact-canvas-stage" style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}>
        {children}
      </div>
      <div className="artifact-canvas-controls" data-artifact-canvas-controls="" role="toolbar" aria-label={webT("artifacts.canvas.toolbarAria")}>
        <button type="button" data-artifact-zoom="out" aria-label={webT("artifacts.canvas.zoomOut")} onClick={() => step("out")}>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true"><path d="M5 12h14" /></svg>
        </button>
        <button type="button" className="artifact-canvas-level" data-artifact-zoom-level="" aria-label={percent + ", " + webT("browser.preview.resetZoom")} onClick={() => step("reset")}>
          <span aria-live="polite">{percent}</span>
        </button>
        <button type="button" data-artifact-zoom="in" aria-label={webT("artifacts.canvas.zoomIn")} onClick={() => step("in")}>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>
        </button>
        <span className="artifact-canvas-divider" aria-hidden="true" />
        <button type="button" data-artifact-zoom="reset" aria-label={webT("artifacts.canvas.fit")} onClick={() => step("reset")}>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4" /></svg>
        </button>
        <button type="button" data-artifact-canvas-grid="" aria-pressed={grid} aria-label={webT("artifacts.canvas.grid")} onClick={() => setGrid((g) => !g)}>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="6" cy="6" r="1.4" /><circle cx="12" cy="6" r="1.4" /><circle cx="18" cy="6" r="1.4" /><circle cx="6" cy="12" r="1.4" /><circle cx="12" cy="12" r="1.4" /><circle cx="18" cy="12" r="1.4" /><circle cx="6" cy="18" r="1.4" /><circle cx="12" cy="18" r="1.4" /><circle cx="18" cy="18" r="1.4" /></svg>
        </button>
      </div>
    </div>
  );
}

