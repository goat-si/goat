// Gap G33: one popup layer. GOAT 2's anchored popups (model picker, context ring) render into the same root as the lifted
// v1 popups instead of in place, so a narrow chat column's overflow clip and the thread sidebar can't cut them off; and
// inside that root a v1 pointer-events-none utility keeps working (the seam's pointer-events: auto rule is in @layer base,
// below Tailwind's utilities, as the rule's own comment always claimed).
import { createRoot } from "react-dom/client";
import { createElement, useRef } from "react";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";

const { V1Boundary } = await import("../V1Boundary");
const { AnchoredPopup } = await import("../../../popup/AnchoredPopup");
const { popupRoot } = await import("../../../popup/popupRoot");

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

function mount(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(node);
  cleanups.push(() => { root.unmount(); host.remove(); });
}

it("a popup wider than the space left of its anchor stays whole and on top inside a clipped narrow column", async () => {
  await page.viewport(1100, 760);
  function Column() {
    const anchor = useRef<HTMLSpanElement | null>(null);
    return createElement("div", null,
      // The thread sidebar beside the column, painted above it as in ThreadFrame.
      createElement("div", { "data-sidebar-stub": "", style: { position: "fixed", left: 44, top: 0, width: 269, height: 760, zIndex: 40, background: "#eee" } }),
      createElement("div", { "data-column": "", style: { position: "fixed", left: 313, top: 0, width: 360, height: 760, overflow: "clip" } },
        createElement("span", { ref: anchor, style: { position: "absolute", left: 200, top: 700, width: 90, height: 28, display: "block" } }),
        createElement(AnchoredPopup, { anchor, placement: { side: "top", align: "end", gap: 8 }, zIndex: 30, children: createElement("div", { "data-panel": "", style: { width: 406, height: 300, background: "#fff" } }) })));
  }
  mount(createElement(Column));
  const panel = () => document.querySelector<HTMLElement>("[data-panel]")!;
  await expect.poll(() => Math.round(panel().getBoundingClientRect().width)).toBe(406);
  expect(panel().closest("[data-v1-portal]")).toBe(popupRoot());
  const box = panel().getBoundingClientRect();
  // Right edge on the anchor's right edge (313 + 200 + 90), 8 px above it, left part reaching over the sidebar.
  expect(Math.round(box.right)).toBe(603);
  expect(Math.round(box.bottom)).toBe(692);
  expect(box.left).toBeLessThan(313);
  for (const x of [box.left + 4, box.left + box.width / 2, box.right - 4]) {
    expect(panel().contains(document.elementFromPoint(x, box.top + 20))).toBe(true);
  }
});

it("a field inside the popup can focus itself on mount", async () => {
  function Focus() {
    const anchor = useRef<HTMLSpanElement | null>(null);
    return createElement("div", null,
      createElement("span", { ref: anchor, style: { position: "fixed", left: 600, top: 600, width: 40, height: 28, display: "block" } }),
      createElement(AnchoredPopup, { anchor, placement: { side: "top", align: "end", gap: 8 }, children: createElement("input", { autoFocus: true, "aria-label": "Search models" }) }));
  }
  mount(createElement(Focus));
  await expect.poll(() => document.activeElement?.getAttribute("aria-label")).toBe("Search models");
});

it("keeps a popup inside the window when its anchor sits near the left edge", async () => {
  await page.viewport(700, 640);
  function Near() {
    const anchor = useRef<HTMLSpanElement | null>(null);
    return createElement("div", null,
      createElement("span", { ref: anchor, style: { position: "fixed", left: 60, top: 600, width: 40, height: 28, display: "block" } }),
      createElement(AnchoredPopup, { anchor, placement: { side: "top", align: "end", gap: 8 }, children: createElement("div", { "data-panel": "", style: { width: 406, height: 100 } }) }));
  }
  mount(createElement(Near));
  const panel = () => document.querySelector<HTMLElement>("[data-panel]")!;
  await expect.poll(() => Math.round(panel().getBoundingClientRect().width)).toBe(406);
  expect(Math.round(panel().getBoundingClientRect().left)).toBe(8);
});

it("a v1 pointer-events-none utility inside the popup root still lets the pointer through", async () => {
  mount(createElement(V1Boundary, null, createElement("span", { className: "pointer-events-none" })));
  const passThrough = document.createElement("div");
  passThrough.className = "pointer-events-none";
  const plain = document.createElement("div");
  popupRoot().append(passThrough, plain);
  cleanups.push(() => { passThrough.remove(); plain.remove(); });
  await expect.poll(() => getComputedStyle(passThrough).pointerEvents).toBe("none");
  expect(getComputedStyle(plain).pointerEvents).toBe("auto");
});
