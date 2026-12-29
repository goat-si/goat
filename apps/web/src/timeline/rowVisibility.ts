// LegendList keeps distant rows mounted. content-visibility skips layout and paint while preserving
// search, selection, focus and accessibility. Wait for a nonzero layout to avoid caching the 90px placeholder.
// Live rows need a final layout. Focus, fullscreen, Find and citation positioning also require layout.
import "./rowVisibility.css";
import { observeResize } from "../lib/observeResize";

const armedRows = new WeakSet<Element>();
const pendingHeightCleanups = new WeakMap<Element, () => void>();
let laidOutRows: IntersectionObserver | null | undefined;

function observedBorderBoxHeight(entry: ResizeObserverEntry): number {
  const box = Array.isArray(entry.borderBoxSize) ? entry.borderBoxSize[0] : entry.borderBoxSize;
  if (box && Number.isFinite(box.blockSize)) return box.blockSize;
  return entry.contentRect.height;
}

function clearPendingHeight(target: Element): void {
  const stop = pendingHeightCleanups.get(target);
  if (stop) {
    pendingHeightCleanups.delete(target);
    stop();
  }
}

function waitForNonZeroHeight(target: Element): void {
  clearPendingHeight(target);
  const stop = observeResize(target, (entries) => {
    for (const entry of entries) {
      if (entry.target !== target) continue;
      if (!armedRows.has(target)) {
        clearPendingHeight(target);
        return;
      }
      if (observedBorderBoxHeight(entry) > 0) {
        clearPendingHeight(target);
        laidOutObserver()?.observe(target);
        return;
      }
    }
  });
  pendingHeightCleanups.set(target, stop);
}

function laidOutObserver(): IntersectionObserver | null {
  if (laidOutRows === undefined) {
    laidOutRows =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            for (const entry of entries) {
              laidOutRows?.unobserve(entry.target);
              if (!armedRows.has(entry.target)) continue;
              if (entry.boundingClientRect.height > 0) {
                entry.target.setAttribute("data-row-laid-out", "");
              } else {
                waitForNonZeroHeight(entry.target);
              }
            }
          });
  }
  return laidOutRows;
}

function unobserveRow(row: HTMLElement): void {
  armedRows.delete(row);
  laidOutRows?.unobserve(row);
  clearPendingHeight(row);
}

export function armTimelineRowSkipping(row: HTMLElement | null): (() => void) | undefined {
  if (row === null) return undefined;
  const observer = laidOutObserver();
  if (observer === null) return undefined;
  armedRows.add(row);
  clearPendingHeight(row);
  observer.observe(row);
  return () => unobserveRow(row);
}

/** Ref callback for a live timeline row frame: clears data-row-laid-out so finalizing gets an unskipped layout frame first. */
export function disarmTimelineRowSkipping(row: HTMLElement | null): (() => void) | undefined {
  if (row === null) return undefined;
  unobserveRow(row);
  row.removeAttribute("data-row-laid-out");
  return () => unobserveRow(row);
}
