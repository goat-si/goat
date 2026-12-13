// PRD Part 5-02 §2.5 (A11) in real Chromium: an off-screen timeline row skips rendering only after it was laid out,
// keeps its real height when skipped (so the virtualized list never stores a placeholder), and live rows, a row with
// a full-screen element and rows under an open find never skip.
import { afterEach, describe, expect, it, vi } from "vitest";
import { armTimelineRowSkipping } from "./rowVisibility.ts";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
});

/** A scroller 400px tall inside the page, with rows of the given heights stacked in it. */
function mountTimeline(heights: readonly number[]): { readonly root: HTMLElement; readonly rows: HTMLElement[] } {
  const root = document.createElement("div");
  root.setAttribute("data-timeline-row-skip", "");
  const scroller = document.createElement("div");
  scroller.style.cssText = "height: 400px; overflow-y: auto; position: relative";
  root.append(scroller);
  const rows = heights.map((height, index) => {
    const row = document.createElement("div");
    row.setAttribute("data-timeline-row-id", "row-" + index);
    const body = document.createElement("p");
    body.style.cssText = "margin: 0; height: " + height + "px";
    body.textContent = "Row " + index;
    row.append(body);
    scroller.append(row);
    return row;
  });
  document.body.append(root);
  for (const row of rows) {
    const cleanup = armTimelineRowSkipping(row);
    if (cleanup) cleanups.push(cleanup);
  }
  return { root, rows };
}

const armed = (row: HTMLElement) => row.hasAttribute("data-row-laid-out");
// content-visibility skips what is inside a row, so ask about the row's content.
// content-visibility skips what is inside a row, so ask about the row content.
const skipped = (row: HTMLElement) => !(row.firstElementChild as HTMLElement).checkVisibility({ contentVisibilityAuto: true });

describe("timeline row skipping", () => {
  it("skips a far row only after it was laid out, at its real height", async () => {
    const { rows } = mountTimeline([300, 300, 300, 300, 300, 300, 300, 300, 300, 640]);
    const far = rows[9] as HTMLElement;
    // The first frame lays every row out unskipped, whatever its place.
    expect(getComputedStyle(far).contentVisibility).toBe("visible");
    expect(far.getBoundingClientRect().height).toBe(640);

    await vi.waitFor(() => expect(rows.every(armed)).toBe(true));
    expect(getComputedStyle(far).contentVisibility).toBe("auto");
    await vi.waitFor(() => expect(skipped(far)).toBe(true));
    // Skipped, the row still reports the height it rendered at, not the 90px placeholder.
    expect(far.getBoundingClientRect().height).toBe(640);
  });

  it("keeps the real height of a row laid out while skipping was off (thread find open)", async () => {
    const { root, rows } = mountTimeline([300, 300, 300, 300, 300, 300, 300, 300, 300, 520]);
    root.removeAttribute("data-timeline-row-skip");
    const far = rows[9] as HTMLElement;
    await vi.waitFor(() => expect(rows.every(armed)).toBe(true));
    expect(getComputedStyle(far).contentVisibility).toBe("visible");

    // Find closes: the row may skip now, and still measures what it rendered at.
    root.setAttribute("data-timeline-row-skip", "");
    await vi.waitFor(() => expect(skipped(far)).toBe(true));
    expect(far.getBoundingClientRect().height).toBe(520);
  });

  it("never skips a live row, a row holding a full-screen element, or any row while find is open", async () => {
    const { root, rows } = mountTimeline([300, 300, 300, 300, 300, 300, 300, 300, 300, 300, 300]);
    const live = rows[8] as HTMLElement;
    live.setAttribute("data-row-live", "");
    const plain = rows[10] as HTMLElement;
    await vi.waitFor(() => expect(rows.every(armed)).toBe(true));
    await vi.waitFor(() => expect(skipped(plain)).toBe(true));
    expect(getComputedStyle(live).contentVisibility).toBe("visible");

    const video = document.createElement("div");
    (rows[9] as HTMLElement).append(video);
    await video.requestFullscreen().catch(() => undefined);
    if (document.fullscreenElement === video) {
      expect(getComputedStyle(rows[9] as HTMLElement).contentVisibility).toBe("visible");
      await document.exitFullscreen();
    }

    // Thread find (and citation positioning) turn skipping off for the whole timeline.
    root.removeAttribute("data-timeline-row-skip");
    expect(getComputedStyle(plain).contentVisibility).toBe("visible");
  });
});
