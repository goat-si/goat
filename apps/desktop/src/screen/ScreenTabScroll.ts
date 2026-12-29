// Chromium can acknowledge a wheel event before smooth scrolling finishes.
// Wait for both the window and inner container to settle so scrollBy cannot double the movement.
import type { AgentTabRef, CdpLease, CdpProjected } from "../preview/automation/AutomationPort.ts";
import { isRefusal } from "./ScreenTabVerify.ts";

const SCROLL_SETTLE_POLL_MS = 40;
const SCROLL_SETTLE_IDLE_MS = 300;
const SCROLL_SETTLE_STABLE_MS = 120;
export const SCROLL_SETTLE_MAX_MS = 1_500;
/** Longest one offsets read may take; a page that blocks its main thread cannot hold the scroll op. */
export const SCROLL_OFFSETS_READ_MS = 250;

export interface ScrollFallbackPort {
  scrollAtPoint?(
    ref: AgentTabRef,
    input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number; readonly frameId?: string },
  ): Promise<{ readonly scrolled: boolean } | { readonly kind: "refused"; readonly reason: string }>;
  scrollOffsetsAtPoint?(
    ref: AgentTabRef,
    point: { readonly x: number; readonly y: number; readonly frameId?: string },
  ): Promise<{ readonly left: number; readonly top: number } | { readonly kind: "refused"; readonly reason: string }>;
}

export interface ScrollOffsets {
  readonly window: string | null;
  readonly inner: string | null;
}

async function within<T>(work: Promise<T>, ms: number): Promise<T | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<null>((resolve) => {
    timer = setTimeout(() => resolve(null), Math.max(1, ms));
  });
  try {
    return await Promise.race([work.catch(() => null), timeout]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

export function scrollOffsetsReader(
  lease: CdpLease,
  port: ScrollFallbackPort,
  tabRef: AgentTabRef,
  point: { readonly x: number; readonly y: number; readonly frameId?: string },
): (ms: number) => Promise<ScrollOffsets> {
  return async (ms) => {
    const readWindow = async (): Promise<string | null> => {
      const metrics = await lease.send("Page.getLayoutMetrics", {});
      if (isRefusal(metrics)) return null;
      const vp = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as Record<string, CdpProjected> | undefined;
      const x = vp?.["pageX"];
      const y = vp?.["pageY"];
      return typeof x === "number" && typeof y === "number" ? `${x},${y}` : null;
    };
    const readInner = async (): Promise<string | null> => {
      if (typeof port.scrollOffsetsAtPoint !== "function") return null;
      const inner = await port.scrollOffsetsAtPoint(tabRef, point);
      return "kind" in inner ? null : `${inner.left},${inner.top}`;
    };
    const [window, inner] = await Promise.all([within(readWindow(), ms), within(readInner(), ms)]);
    return { window, inner };
  };
}

const differs = (a: string | null, b: string | null): boolean => a !== null && b !== null && a !== b;

// Compare only successful reads of the same offset. Timeouts cannot establish movement.
export async function waitForScrollToSettle(
  read: (ms: number) => Promise<ScrollOffsets>,
  start: ScrollOffsets,
  budgetMs: number,
): Promise<boolean> {
  const startedAt = Date.now();
  let last = start;
  let lastChangeAt = startedAt;
  let moved = false;
  while (Date.now() - startedAt < budgetMs) {
    await new Promise((resolve) => setTimeout(resolve, SCROLL_SETTLE_POLL_MS));
    const left = budgetMs - (Date.now() - startedAt);
    if (left <= 0) break;
    const current = await read(Math.min(SCROLL_OFFSETS_READ_MS, left));
    const at = Date.now();
    if (differs(current.window, last.window) || differs(current.inner, last.inner)) {
      lastChangeAt = at;
      moved = moved || differs(current.window, start.window) || differs(current.inner, start.inner);
    }
    last = {
      window: current.window ?? last.window,
      inner: current.inner ?? last.inner,
    };
    if (!moved && at - startedAt >= SCROLL_SETTLE_IDLE_MS) break;
    if (moved && at - lastChangeAt >= SCROLL_SETTLE_STABLE_MS) break;
  }
  return moved || differs(last.window, start.window) || differs(last.inner, start.inner);
}
