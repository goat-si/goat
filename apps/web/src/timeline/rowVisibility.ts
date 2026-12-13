// PRD Part 5-02 §2.5 (A11): a long thread's rows that are off screen and at rest skip their layout and paint, so a
// frame costs the same however long the thread is. LegendList (MessagesTimeline) mounts the rows near the viewport plus
// pinned rows far from it (the first and last message, a held selection, playing audio, a citation target); those far
// rows are what a frame keeps laying out for nothing. rowVisibility.css gives them content-visibility: auto, which skips
// an off-screen row but keeps it focusable, selectable, findable and in the accessibility tree.
//
// A row only skips once it has been laid out at its real height: until then the browser would report the 90px
// placeholder and LegendList would store it as the row's size. Every row records its rendered height
// (contain-intrinsic-block-size: auto), and this observer marks it data-row-laid-out in its first callback, which comes
// after the frame that laid the row out and recorded that height. Live rows (streaming, working, thinking), a row
// holding focus or a full-screen app, and every row while find is open or a citation is positioning never skip.
import "./rowVisibility.css";

let laidOutRows: IntersectionObserver | null | undefined;

function laidOutObserver(): IntersectionObserver | null {
  if (laidOutRows === undefined) {
    laidOutRows =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            for (const entry of entries) {
              entry.target.setAttribute("data-row-laid-out", "");
              laidOutRows?.unobserve(entry.target);
            }
          });
  }
  return laidOutRows;
}

/** Ref callback for a timeline row frame (.messages-timeline-row-frame); returns the cleanup React 19 runs on unmount. */
export function armTimelineRowSkipping(row: HTMLElement | null): (() => void) | undefined {
  const observer = row === null ? null : laidOutObserver();
  if (row === null || observer === null) return undefined;
  observer.observe(row);
  return () => observer.unobserve(row);
}
