// PRD Part 5-02 §2.5 (A11) in real Chromium: an off-screen timeline row frame skips rendering only after it was laid
// out, keeps its real height when skipped (so the virtualized list never stores a placeholder), keeps visible/nearby
// rows rendered, never clips wide assistant tables extending into the right gutter, and never skips live rows,
// full-screen MCP apps, or rows under an open find.
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { armTimelineRowSkipping, disarmTimelineRowSkipping } from "./rowVisibility.ts";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
});

/** A scroller 400px tall inside the page, with full-width row frames of the given heights stacked in it. */
function mountTimeline(heights: readonly number[]): { readonly root: HTMLElement; readonly rows: HTMLElement[] } {
  const root = document.createElement("div");
  root.setAttribute("data-timeline-row-skip", "");
  const scroller = document.createElement("div");
  scroller.style.cssText = "height: 400px; overflow-y: auto; position: relative";
  root.append(scroller);
  const rows = heights.map((height, index) => {
    const frame = document.createElement("div");
    frame.className = "messages-timeline-row-frame";
    const lane = document.createElement("div");
    lane.className = "chat-content-lane";
    const row = document.createElement("div");
    row.setAttribute("data-timeline-row-id", "row-" + index);
    const body = document.createElement("p");
    body.style.cssText = "margin: 0; height: " + height + "px";
    body.textContent = "Row " + index;
    row.append(body);
    lane.append(row);
    frame.append(lane);
    scroller.append(frame);
    return frame;
  });
  document.body.append(root);
  for (const frame of rows) {
    const cleanup = armTimelineRowSkipping(frame);
    if (cleanup) cleanups.push(cleanup);
  }
  return { root, rows };
}

const armed = (frame: HTMLElement) => frame.hasAttribute("data-row-laid-out");
// content-visibility skips what is inside a frame, so ask about the frame's content.
const skipped = (frame: HTMLElement) =>
  !(frame.firstElementChild as HTMLElement).checkVisibility({ contentVisibilityAuto: true });
// Chromium decides whether a content-visibility: auto row is near the viewport in the next rendering update; read in
// between, every newly armed row reports skipped. The second rAF callback runs after that update.
const afterRenderedFrame = () =>
  new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));

describe("timeline row skipping", () => {
  it("skips a far row only after it was laid out, at its real height, while nearby rows stay rendered", async () => {
    const { rows } = mountTimeline([300, 300, 300, 300, 300, 300, 300, 300, 300, 640]);
    const visible = rows[0] as HTMLElement;
    const nearby = rows[1] as HTMLElement;
    const far = rows[9] as HTMLElement;
    // The first frame lays every row out unskipped, whatever its place.
    expect(getComputedStyle(far).contentVisibility).toBe("visible");
    expect(far.getBoundingClientRect().height).toBe(640);

    await vi.waitFor(() => expect(rows.every(armed)).toBe(true));
    expect(getComputedStyle(far).contentVisibility).toBe("auto");
    await afterRenderedFrame();
    await vi.waitFor(() => expect(skipped(far)).toBe(true));
    // Visible and near-viewport rows remain rendered; the skipped far row keeps its 640px height.
    expect(skipped(visible)).toBe(false);
    expect(skipped(nearby)).toBe(false);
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
    await afterRenderedFrame();
    await vi.waitFor(() => expect(skipped(far)).toBe(true));
    expect(far.getBoundingClientRect().height).toBe(520);
  });

  it("does not clip a wide assistant table extending into the right gutter when skipping is armed", async () => {
    await page.viewport(1440, 900);
    const root = document.createElement("div");
    root.setAttribute("data-timeline-row-skip", "");
    root.style.cssText = "width: 1440px; margin: 0; padding: 0;";
    const frame = document.createElement("div");
    frame.className = "messages-timeline-row-frame";
    frame.style.cssText = "width: 100%;";
    const lane = document.createElement("div");
    lane.style.cssText = "width: 832px; margin: 0 auto;";
    const table = document.createElement("div");
    // Mirrors lift-entry.css assistant table widening into the right gutter beyond the 832px prose column.
    table.style.cssText = "width: 1040px; height: 120px; background: rgb(20, 40, 60);";
    table.dataset.testid = "wide-table";
    lane.append(table);
    frame.append(lane);
    root.append(frame);
    document.body.append(root);
    const cleanup = armTimelineRowSkipping(frame);
    if (cleanup) cleanups.push(cleanup);

    await vi.waitFor(() => expect(armed(frame)).toBe(true));
    expect(getComputedStyle(frame).contentVisibility).toBe("auto");
    await afterRenderedFrame();

    const laneRect = lane.getBoundingClientRect();
    const tableRect = table.getBoundingClientRect();
    // 60px right of the 832px column lies in the right gutter; hit-testing must reach the table, not be clipped.
    const gutterX = laneRect.right + 60;
    const midY = tableRect.top + tableRect.height / 2;
    expect(tableRect.right).toBeGreaterThan(gutterX);
    expect(document.elementFromPoint(gutterX, midY)).toBe(table);
  });

  it("never skips a live row, a row holding a full-screen MCP app, or any row while find is open", async () => {
    const { root, rows } = mountTimeline([300, 300, 300, 300, 300, 300, 300, 300, 300, 300, 300]);
    const live = rows[8] as HTMLElement;
    live.setAttribute("data-row-live", "");
    const appRow = rows[9] as HTMLElement;
    const mcpApp = document.createElement("div");
    mcpApp.setAttribute("data-fullscreen", "true");
    appRow.append(mcpApp);
    const plain = rows[10] as HTMLElement;

    await vi.waitFor(() => expect(rows.every(armed)).toBe(true));
    await afterRenderedFrame();
    await vi.waitFor(() => expect(skipped(plain)).toBe(true));
    expect(getComputedStyle(live).contentVisibility).toBe("visible");
    expect(getComputedStyle(appRow).contentVisibility).toBe("visible");
    expect(skipped(appRow)).toBe(false);

    // Exiting full-screen lets the far row skip again.
    mcpApp.setAttribute("data-fullscreen", "false");
    expect(getComputedStyle(appRow).contentVisibility).toBe("auto");
    await afterRenderedFrame();
    await vi.waitFor(() => expect(skipped(appRow)).toBe(true));

    // Thread find (and citation positioning) turn skipping off for the whole timeline.
    root.removeAttribute("data-timeline-row-skip");
    expect(getComputedStyle(plain).contentVisibility).toBe("visible");
  });

  it("defers arming a 0px row until it lays out at a non-zero height", async () => {
    const { rows } = mountTimeline([0, 300, 300, 300, 300, 300, 300, 300, 300, 300]);
    const zeroRow = rows[0] as HTMLElement;
    const body = zeroRow.querySelector("p") as HTMLElement;
    await afterRenderedFrame();
    await afterRenderedFrame();
    expect(armed(zeroRow)).toBe(false);
    expect(getComputedStyle(zeroRow).contentVisibility).toBe("visible");

    body.style.height = "240px";
    await vi.waitFor(() => expect(armed(zeroRow)).toBe(true));
    expect(zeroRow.getBoundingClientRect().height).toBe(240);
  });

  it("disarms live rows and ignores late observer callbacks after disarming", async () => {
    const { rows } = mountTimeline([300, 300]);
    const row = rows[0] as HTMLElement;
    // Immediately disarm before the first IntersectionObserver callback fires.
    const disarmCleanup = disarmTimelineRowSkipping(row);
    if (disarmCleanup) cleanups.push(disarmCleanup);
    await afterRenderedFrame();
    await afterRenderedFrame();
    expect(armed(row)).toBe(false);
    expect(getComputedStyle(row).contentVisibility).toBe("visible");

    // Finalizing re-arms only after an unskipped layout frame at the new finalized height.
    const body = row.querySelector("p") as HTMLElement;
    body.style.height = "460px";
    const armCleanup = armTimelineRowSkipping(row);
    if (armCleanup) cleanups.push(armCleanup);
    expect(armed(row)).toBe(false);
    expect(row.getBoundingClientRect().height).toBe(460);
    await vi.waitFor(() => expect(armed(row)).toBe(true));
    expect(row.getBoundingClientRect().height).toBe(460);
  });
});
