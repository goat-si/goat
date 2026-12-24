// The sidebar moves its rows with Web Animations, which the app's CSS rule for reduced motion cannot reach.
import { afterEach, expect, it } from "vitest";
import { createSidebarListMotion } from "./Sidebar.motion.ts";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.documentElement.removeAttribute("data-reduced-motion");
});

function list(rows: number) {
  const ul = document.createElement("ul");
  ul.style.cssText = "position:relative;margin:0;padding:0;width:200px;list-style:none";
  for (let i = 0; i < rows; i += 1) {
    const row = document.createElement("li");
    row.style.height = "30px";
    row.textContent = `Row ${i}`;
    ul.append(row);
  }
  document.body.append(ul);
  const motion = createSidebarListMotion(ul);
  motion.update(false);
  cleanups.push(() => { motion.dispose(); ul.remove(); });
  return { ul, motion };
}

it("slides the rows below a removed row", () => {
  const { ul, motion } = list(3);
  ul.firstElementChild!.remove();
  motion.update(true);
  expect(ul.getAnimations({ subtree: true }).length).toBeGreaterThan(0);
});

it("moves nothing while the app's Reduce motion switch is on", () => {
  document.documentElement.setAttribute("data-reduced-motion", "true");
  const { ul, motion } = list(3);
  ul.firstElementChild!.remove();
  motion.update(true);
  expect(ul.getAnimations({ subtree: true })).toEqual([]);
  expect(ul.children).toHaveLength(2);
  motion.release();
  ul.prepend(ul.lastElementChild!);
  motion.update(false);
  expect(ul.getAnimations({ subtree: true })).toEqual([]);
});

it("follows the switch when it changes while the list is open", () => {
  const { ul, motion } = list(4);
  document.documentElement.setAttribute("data-reduced-motion", "true");
  ul.firstElementChild!.remove();
  motion.update(true);
  expect(ul.getAnimations({ subtree: true })).toEqual([]);
  document.documentElement.removeAttribute("data-reduced-motion");
  ul.firstElementChild!.remove();
  motion.update(true);
  expect(ul.getAnimations({ subtree: true }).length).toBeGreaterThan(0);
});
