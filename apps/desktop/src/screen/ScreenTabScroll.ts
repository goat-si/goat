// Scroll helpers for ScreenTabOps' scroll op: the fallback port surface and the settle wait.
// A wheel scroll can animate for a few hundred ms after Chromium acks it (smooth scrolling on macOS), and a wheel
// over an inner container moves the container, not the window. The scroll op reads both until they stop moving
// before it decides the wheel did nothing; an early read made the scrollBy fallback stack on top of the wheel.
import type { AgentTabRef, CdpLease, CdpProjected } from "../preview/automation/AutomationPort.ts";
import { isRefusal } from "./ScreenTabVerify.ts";

const SCROLL_SETTLE_POLL_MS = 40;
const SCROLL_SETTLE_IDLE_MS = 300;
const SCROLL_SETTLE_STABLE_MS = 120;
export const SCROLL_SETTLE_MAX_MS = 1_500;

export interface ScrollFallbackPort {
  scrollAtPoint?(
    ref: AgentTabRef,
    input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number },
  ): Promise<{ readonly scrolled: boolean } | { readonly kind: "refused"; readonly reason: string }>;
  scrollOffsetsAtPoint?(
    ref: AgentTabRef,
    point: { readonly x: number; readonly y: number },
  ): Promise<{ readonly left: number; readonly top: number } | { readonly kind: "refused"; readonly reason: string }>;
}

/** Reads the window offsets and the offsets of the scrollable container under `point` as one comparable string. */
export function scrollOffsetsReader(
  lease: CdpLease,
  port: ScrollFallbackPort,
  tabRef: AgentTabRef,
  point: { readonly x: number; readonly y: number },
): () => Promise<string> {
  return async () => {
    const metrics = await lease.send("Page.getLayoutMetrics", {});
    let windowOffsets = "";
    if (!isRefusal(metrics)) {
      const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
      windowOffsets = `${String(vp?.["pageX"])},${String(vp?.["pageY"])}`;
    }
    let innerOffsets = "";
    if (typeof port.scrollOffsetsAtPoint === "function") {
      const inner = await port.scrollOffsetsAtPoint(tabRef, point);
      if (!("kind" in inner)) innerOffsets = `${inner.left},${inner.top}`;
    }
    return `${windowOffsets}|${innerOffsets}`;
  };
}

/** Polls scroll offsets until they stop changing; true when anything moved from `start`. */
export async function waitForScrollToSettle(read: () => Promise<string>, start: string, budgetMs: number): Promise<boolean> {
  const startedAt = Date.now();
  let last = start;
  let lastChangeAt = startedAt;
  let moved = false;
  while (Date.now() - startedAt < budgetMs) {
    await new Promise((resolve) => setTimeout(resolve, SCROLL_SETTLE_POLL_MS));
    const current = await read();
    const at = Date.now();
    if (current !== last) {
      last = current;
      lastChangeAt = at;
      moved = true;
      continue;
    }
    if (!moved && at - startedAt >= SCROLL_SETTLE_IDLE_MS) break;
    if (moved && at - lastChangeAt >= SCROLL_SETTLE_STABLE_MS) break;
  }
  return moved;
}
