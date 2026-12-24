// The counts on the rail are text the person reads: at least 12px, on the rail, and never over the icon they belong to.
import "../app.css";
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, describe, expect, it } from "vitest";
import * as P from "../paper/parts.tsx";
import { railCountLabel, railCountStyle, wideRailCountStyle } from "./railFooter.ts";

let cleanup = () => {};
afterEach(() => {
  cleanup();
  for (const name of ["data-high-contrast", "class"]) document.documentElement.removeAttribute(name);
});

function mountRail(count: number) {
  const host = document.createElement("div");
  host.style.cssText = "height:400px;display:flex";
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => {
    root.unmount();
    host.remove();
  };
  const inbox = <div data-item="inbox" style={{ position: "relative" }}><P.RailInbox button={{}} /><P.RailBadge count={count} /></div>;
  flushSync(() => root.render(
    <P.Rail home={null} more={null} bottom={null} extra={null}
      main={<div data-item="main"><P.RailMainBot button={{}} badge={<P.RailBadge count={count} />} face={createElement("svg", { width: 17, height: 17 })} /></div>}
      nav={<div data-rail-nav-scroll="">{inbox}</div>} />,
  ));
  return host;
}

/** How far two boxes lie over each other, in square pixels. */
const overlap = (a: DOMRect, b: DOMRect) =>
  Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) * Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));

describe("counts on the rail", () => {
  for (const [look, set] of [
    ["light", () => {}],
    ["dark", () => document.documentElement.classList.add("dark")],
    ["high contrast", () => document.documentElement.setAttribute("data-high-contrast", "true")],
  ] as const) {
    for (const [count, label] of [[3, "3"], [12, "12"], [140, "99+"]] as const) {
      it("reads " + label + " at 12px beside the icon in " + look, () => {
        set();
        const host = mountRail(count);
        const rail = host.firstElementChild!.getBoundingClientRect();
        const clip = host.querySelector("[data-rail-nav-scroll]")!.getBoundingClientRect();
        for (const item of ["main", "inbox"]) {
          const at = host.querySelector('[data-item="' + item + '"]')!;
          const mark = at.querySelector<HTMLElement>("[data-rail-count]")!;
          const box = mark.getBoundingClientRect();
          expect(mark.textContent).toBe(label);
          expect(Number.parseFloat(getComputedStyle(mark).fontSize)).toBeGreaterThanOrEqual(12);
          expect(mark.scrollWidth, "the number fits its mark").toBeLessThanOrEqual(mark.clientWidth);
          expect(box.left).toBeGreaterThanOrEqual(rail.left);
          expect(box.right).toBeLessThanOrEqual(rail.right);
          // One digit may touch the empty corner of the icon. More digits stay above it.
          expect(overlap(box, at.querySelector("svg")!.getBoundingClientRect()), item).toBeLessThanOrEqual(count > 9 ? 8 : 10);
          if (item === "inbox") expect(box.top, "the scrolling part does not cut it").toBeGreaterThanOrEqual(clip.top);
        }
      });
    }
  }

  it("shares its shape with the update count in the footer", () => {
    expect([railCountStyle.fontSize, wideRailCountStyle.fontSize]).toEqual([12, 12]);
    expect([9, 10, 99, 100].map(railCountLabel)).toEqual(["9", "10", "99", "99+"]);
  });
});
