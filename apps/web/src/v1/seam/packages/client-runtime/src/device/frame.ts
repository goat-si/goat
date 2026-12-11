// Seam (devlog 2026-12-08-v1-packages-mirror-cleanup-phase3): the web's version of v1 packages/client-runtime/src/device/frame.ts,
// moved unchanged from the former web copy apps/web/src/v1/packages/client-runtime/src/device/frame.ts except its relative imports,
// which now name packages/client-runtime (the web uses that package in place) or a sibling seam module.
// Web only: the WebGL frame renderer in seam/goat2/device; the phone's WebView draws with packages/client-runtime's 2D canvas sink.
// src/v1/aliases.json answers the module's specifier with this file for the v1 tree; files inside packages/client-runtime keep
// the package's own module, which the phone's WebView draws with (Stage 3 PR-5 retired the package bridges).
import { createWebGLFrameRenderer, type WebGLFrameRenderer } from "../../../../goat2/device/webglFrameRenderer";

/** A synchronous, borrowed frame. The producer releases its source after present returns. */
export interface DeviceFrameSink {
  readonly present: (source: CanvasImageSource, width: number, height: number) => boolean;
  readonly reclaim?: () => void;
  readonly dispose?: () => void;
}

const renderers = new WeakMap<HTMLCanvasElement, WebGLFrameRenderer>();
const active = new Set<{ canvas: WeakRef<HTMLCanvasElement>; renderer: WeakRef<WebGLFrameRenderer> }>();
let listening = false;
function ensureVisibilityListener() {
  if (listening || typeof document === "undefined" || typeof WeakRef === "undefined") return;
  listening = true;
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) return;
    for (const entry of active) {
      const canvas = entry.canvas.deref();
      const renderer = entry.renderer.deref();
      if (!canvas || !renderer || renderers.get(canvas) !== renderer) { active.delete(entry); continue; }
      const alreadyZeroed = !canvas.isConnected && canvas.width === 0 && canvas.height === 0;
      if (alreadyZeroed) {
        renderer.dispose(); renderers.delete(canvas); active.delete(entry);
      } else {
        renderer.reclaim();
      }
    }
  });
}
export function presentCanvasRgbaSnapshot(canvas: HTMLCanvasElement, pixels: Uint8Array, width: number, height: number, flipY = false): boolean {
  return renderers.get(canvas)?.presentRgba(pixels, width, height, flipY) ?? false;
}
export function reclaimCanvasFrameSink(canvas: HTMLCanvasElement): void { renderers.get(canvas)?.reclaim(); }
export function disposeCanvasFrameSink(canvas: HTMLCanvasElement): void { renderers.get(canvas)?.dispose(); renderers.delete(canvas); }

export function createCanvasFrameSink(canvas: HTMLCanvasElement, onFrame?: (width: number, height: number) => void): DeviceFrameSink {
  disposeCanvasFrameSink(canvas);
  const renderer = createWebGLFrameRenderer(canvas);
  renderers.set(canvas, renderer);
  if (typeof WeakRef !== "undefined") active.add({ canvas: new WeakRef(canvas), renderer: new WeakRef(renderer) });
  ensureVisibilityListener();
  return {
    present(source, width, height) { const ok = renderer.present(source, width, height); if (ok) onFrame?.(width, height); return ok; },
    reclaim: () => renderer.reclaim(),
    dispose() { renderer.dispose(); if (renderers.get(canvas) === renderer) renderers.delete(canvas); },
  };
}
