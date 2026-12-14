// Pure post-first-paint scheduling primitives (zero feature imports).
import { useEffect, useState } from "react";

export const POST_PAINT_DEFER_MS = 150;

export type FrameHandle =
  | { readonly kind: "raf"; readonly id: number }
  | { readonly kind: "timeout"; readonly id: ReturnType<typeof setTimeout> };

export function scheduleNextFrame(callback: () => void): FrameHandle {
  if (typeof globalThis.requestAnimationFrame === "function") {
    return { kind: "raf", id: globalThis.requestAnimationFrame(callback) };
  }
  return { kind: "timeout", id: setTimeout(callback, 0) };
}

export function cancelNextFrame(handle: FrameHandle): void {
  if (handle.kind === "raf") {
    if (typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(handle.id);
    }
    return;
  }
  clearTimeout(handle.id);
}

/**
 * Waits one animation frame (~16ms) so Frame-0 commits before loading and mounting a coordinator.
 */
export function useAfterFirstFrameReady(): boolean {
  const [ready, setReady] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- defers coordinator module eval by one frame past Frame-0 paint
  useEffect(() => {
    if (ready) return;
    const handle = scheduleNextFrame(() => setReady(true));
    return () => cancelNextFrame(handle);
  }, [ready]);
  return ready;
}

/** Waits past initial paint settlement (150ms) for non-urgent background workers and notices. */
export function usePostPaintReady(): boolean {
  const [ready, setReady] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- defers non-urgent background coordinator mount past Frame-0 paint
  useEffect(() => {
    if (ready) return;
    const timer = setTimeout(() => setReady(true), POST_PAINT_DEFER_MS);
    return () => clearTimeout(timer);
  }, [ready]);
  return ready;
}
