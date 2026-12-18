// PRD Part 5-02 §2.5 (A11): a long thread's rows that are off screen and at rest skip their layout and paint, so a
// frame costs the same however long the thread is. LegendList (MessagesTimeline) mounts the rows near the viewport plus
// pinned rows far from it (the first and last message, a held selection, playing audio, a citation target); those far
// rows are what a frame keeps laying out for nothing. rowVisibility.css gives them content-visibility: auto, which skips
// an off-screen row but keeps it focusable, selectable, findable and in the accessibility tree.
//
// A row only skips once it has been laid out at its real non-zero height: until then the browser would report the 90px
// placeholder and LegendList would store it as the row's size. Every row records its rendered height
// (contain-intrinsic-block-size: auto), and this observer marks it data-row-laid-out in its first callback with
// height > 0, which comes after the frame that laid the row out and recorded that height. Live rows (streaming,
// working, thinking), a row holding focus or a full-screen app, and every row while find is open or a citation is
// positioning never skip — live rows are explicitly disarmed so finalizing a live row gives it a full unskipped layout
// frame at its finalized height before content-visibility: auto arms.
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

/** Ref callback for a resting timeline row frame (.messages-timeline-row-frame); returns the cleanup React 19 runs on unmount. */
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
