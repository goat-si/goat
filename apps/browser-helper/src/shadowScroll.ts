// Shadow-DOM-piercing scroll offset reader & scrollBy fallback for headless browser-helper (B012).
import type { PageLike } from "./pageAdapter.ts";

const MAX_SHADOW_DESCENT_DEPTH = 32;
const MAX_SHADOW_ASCENT_HOPS = 512;

function buildDeepElementHitSnippet(rx: number, ry: number): string {
  return `
    let doc = document;
    let curX = ${rx}, curY = ${ry};
    let el = typeof document.elementFromPoint === "function" ? document.elementFromPoint(${rx}, ${ry}) : null;
    for (let depth = 0; el && depth < ${MAX_SHADOW_DESCENT_DEPTH}; depth += 1) {
      if (el.shadowRoot && typeof el.shadowRoot.elementFromPoint === "function") {
        const inner = el.shadowRoot.elementFromPoint(curX, curY);
        if (!inner || inner === el) break;
        el = inner;
        continue;
      }
      if (el.tagName === "IFRAME" && el.contentDocument && typeof el.contentDocument.elementFromPoint === "function") {
        const rect = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : null;
        if (!rect) break;
        const nextX = curX - rect.left, nextY = curY - rect.top;
        const inner = el.contentDocument.elementFromPoint(nextX, nextY);
        if (!inner) break;
        doc = el.contentDocument;
        curX = nextX;
        curY = nextY;
        el = inner;
        continue;
      }
      break;
    }
    const win = doc.defaultView || window;
    const styleOf = (node) => (typeof win.getComputedStyle === "function" ? win.getComputedStyle(node) : getComputedStyle(node));
    const nextParent = (node) =>
      node.assignedSlot ??
      node.parentElement ??
      (node.parentNode && node.parentNode.nodeType === 11 ? node.parentNode.host : null);
  `;
}

export function buildShadowScrollOffsetsExpression(x: number, y: number): string {
  const rx = Math.round(x);
  const ry = Math.round(y);
  return `(() => {
    ${buildDeepElementHitSnippet(rx, ry)}
    const scrollable = (node) => {
      if (!node || node === doc.documentElement || node === doc.body || node === document.documentElement || node === document.body) return false;
      const st = styleOf(node);
      const ok = (v) => v === "auto" || v === "scroll" || v === "overlay";
      return (ok(st.overflowY) && node.scrollHeight > node.clientHeight + 1) || (ok(st.overflowX) && node.scrollWidth > node.clientWidth + 1);
    };
    let found = null;
    for (let hops = 0; el && hops < ${MAX_SHADOW_ASCENT_HOPS}; hops += 1) {
      if (scrollable(el)) {
        found = el;
        break;
      }
      el = nextParent(el);
    }
    return [Number(win.scrollX), Number(win.scrollY), found ? Number(found.scrollLeft) : 0, found ? Number(found.scrollTop) : 0];
  })()`;
}

export function buildShadowScrollAtPointExpression(x: number, y: number, deltaX: number, deltaY: number): string {
  const rx = Math.round(x);
  const ry = Math.round(y);
  const dx = Math.round(deltaX);
  const dy = Math.round(deltaY);
  return `(() => {
    const dx = ${dx}, dy = ${dy};
    ${buildDeepElementHitSnippet(rx, ry)}
    const canScroll = (node) => {
      if (!node || node === doc.documentElement || node === doc.body || node === document.documentElement || node === document.body) return false;
      const st = styleOf(node);
      const ovY = st.overflowY, ovX = st.overflowX;
      const yOk = dy !== 0 && (ovY === "auto" || ovY === "scroll" || ovY === "overlay") && node.scrollHeight > node.clientHeight + 1;
      const xOk = dx !== 0 && (ovX === "auto" || ovX === "scroll" || ovX === "overlay") && node.scrollWidth > node.clientWidth + 1;
      return yOk || xOk;
    };
    for (let hops = 0; el && hops < ${MAX_SHADOW_ASCENT_HOPS}; hops += 1) {
      if (canScroll(el)) {
        const beforeTop = el.scrollTop, beforeLeft = el.scrollLeft;
        el.scrollBy({ left: dx, top: dy, behavior: "instant" });
        if (el.scrollTop !== beforeTop || el.scrollLeft !== beforeLeft) return true;
      }
      el = nextParent(el);
    }
    if (win !== window) {
      const beforeWinY = win.scrollY, beforeWinX = win.scrollX;
      win.scrollBy({ left: dx, top: dy, behavior: "instant" });
      if (win.scrollY !== beforeWinY || win.scrollX !== beforeWinX) return true;
    }
    const beforeY = window.scrollY, beforeX = window.scrollX;
    window.scrollBy({ left: dx, top: dy, behavior: "instant" });
    return window.scrollY !== beforeY || window.scrollX !== beforeX;
  })()`;
}

export function parseShadowScrollOffsets(
  raw: unknown,
): { readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null {
  if (!Array.isArray(raw) || raw.length !== 4) return null;
  const [windowX, windowY, innerLeft, innerTop] = raw as [unknown, unknown, unknown, unknown];
  if (
    typeof windowX !== "number" || !Number.isFinite(windowX) ||
    typeof windowY !== "number" || !Number.isFinite(windowY) ||
    typeof innerLeft !== "number" || !Number.isFinite(innerLeft) ||
    typeof innerTop !== "number" || !Number.isFinite(innerTop)
  ) {
    return null;
  }
  return { windowX, windowY, innerLeft, innerTop };
}

const WHEEL_SETTLE_POLL_MS = 30;
const WHEEL_SETTLE_MAX_MS = 150;

/** Dispatches mouseWheel, waits briefly for async wheel scroll to settle, and falls back only on positively observed 0px movement. */
export async function dispatchWheelWithShadowFallback(
  page: PageLike,
  pt: { readonly x: number; readonly y: number },
  deltaX: number,
  deltaY: number,
  beforeOffsets: { readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null,
  expired: () => boolean,
): Promise<void> {
  await page.mouseWheel(pt.x, pt.y, deltaX, deltaY);
  if ((deltaX === 0 && deltaY === 0) || beforeOffsets === null || expired()) return;
  if (typeof page.scrollOffsetsAtPoint !== "function" || typeof page.scrollAtPoint !== "function") return;
  const startedAt = Date.now();
  let lastValidAfter: { readonly windowX: number; readonly windowY: number; readonly innerLeft: number; readonly innerTop: number } | null = null;
  for (;;) {
    const afterOffsets = await page.scrollOffsetsAtPoint(pt.x, pt.y).catch(() => null);
    if (afterOffsets !== null) {
      lastValidAfter = afterOffsets;
      const moved =
        afterOffsets.windowX !== beforeOffsets.windowX ||
        afterOffsets.windowY !== beforeOffsets.windowY ||
        afterOffsets.innerLeft !== beforeOffsets.innerLeft ||
        afterOffsets.innerTop !== beforeOffsets.innerTop;
      if (moved) return;
    }
    const elapsed = Date.now() - startedAt;
    if (elapsed >= WHEEL_SETTLE_MAX_MS || expired()) break;
    await new Promise((resolve) => setTimeout(resolve, Math.min(WHEEL_SETTLE_POLL_MS, WHEEL_SETTLE_MAX_MS - elapsed)));
  }
  // Never fall back when the post-wheel probe failed (lastValidAfter === null); only fall back on positively observed 0px movement.
  if (lastValidAfter !== null && !expired()) {
    await page.scrollAtPoint(pt.x, pt.y, deltaX, deltaY).catch(() => false);
  }
}
