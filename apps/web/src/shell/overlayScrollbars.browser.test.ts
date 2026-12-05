import { afterEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import "../app.css";
import { installOverlayScrollbars, SCROLL_AREA_ATTRIBUTE, SCROLLBAR_HIDE_DELAY_MS, SCROLLING_ATTRIBUTE } from "./overlayScrollbars.ts";

// The state that drives the overlay scrollbars (app.css + overlayScrollbars.ts). Chromium exposes the painted thumb
// colour as the scroller's computed scrollbar-color; e2e/overlay-scrollbars.spec.ts checks the painted pixels.
const cleanup: Array<() => void> = [];
afterEach(() => { for (const fn of cleanup.splice(0)) fn(); });

const HIDDEN = "rgba(0, 0, 0, 0) rgba(0, 0, 0, 0)";
const SHOWN = "rgb(217, 217, 217) rgba(0, 0, 0, 0)";

function scroller(style: Partial<CSSStyleDeclaration> = {}): HTMLElement {
  const el = document.createElement("div");
  el.tabIndex = 0;
  Object.assign(el.style, { height: "120px", width: "200px", overflowY: "auto" }, style);
  const content = document.createElement("div");
  content.style.height = "2000px";
  el.append(content);
  const away = document.createElement("button");
  away.textContent = "away";
  document.body.append(el, away);
  cleanup.push(() => { el.remove(); away.remove(); });
  return el;
}

function install(): void {
  cleanup.push(installOverlayScrollbars());
}

const thumb = (el: Element) => getComputedStyle(el).scrollbarColor;

it("shows the thumb only while the pointer is over the scroll container", async () => {
  install();
  const el = scroller();
  expect(thumb(el)).toBe(HIDDEN);
  await userEvent.hover(el);
  await expect.poll(() => thumb(el)).toBe(SHOWN);
  expect(el.hasAttribute(SCROLL_AREA_ATTRIBUTE)).toBe(true);
  expect(getComputedStyle(el).transitionProperty).toBe("--goat2-scrollbar-thumb");
  const width = el.clientWidth;
  await userEvent.hover(document.querySelector("button")!);
  await expect.poll(() => thumb(el)).toBe(HIDDEN);
  expect(el.clientWidth, "the gutter keeps its width").toBe(width);
});

it("shows the thumb while the container scrolls from the keyboard and hides it after the delay", async () => {
  install();
  const el = scroller();
  await userEvent.hover(document.querySelector("button")!);
  el.focus();
  const start = performance.now();
  await userEvent.keyboard("{PageDown}");
  await expect.poll(() => el.scrollTop).toBeGreaterThan(0);
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  await expect.poll(() => thumb(el)).toBe(SHOWN);
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE), { timeout: 3000 }).toBe(false);
  expect(performance.now() - start).toBeGreaterThanOrEqual(SCROLLBAR_HIDE_DELAY_MS - 50);
  await expect.poll(() => thumb(el)).toBe(HIDDEN);
});

it("keeps the thumb while scroll events keep coming", async () => {
  install();
  const el = scroller();
  const started = performance.now();
  while (performance.now() - started < SCROLLBAR_HIDE_DELAY_MS * 1.5) {
    el.scrollTop += 10;
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  }
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE), { timeout: 3000 }).toBe(false);
});

it("leaves explicit choices and shadow-DOM views alone", () => {
  install();
  expect(getComputedStyle(scroller({ scrollbarWidth: "none" })).scrollbarWidth).toBe("none");
  const diffs = document.createElement("diffs-container");
  document.body.append(diffs);
  cleanup.push(() => diffs.remove());
  expect(getComputedStyle(diffs).scrollbarColor).toBe("auto");
  expect(getComputedStyle(scroller()).scrollbarWidth).toBe("thin");
});

it("removes its listeners and marks when uninstalled", async () => {
  const uninstall = installOverlayScrollbars();
  const el = scroller();
  el.scrollTop = 50;
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  uninstall();
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(false);
  expect(el.hasAttribute(SCROLL_AREA_ATTRIBUTE)).toBe(false);
  el.scrollTop = 100;
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(false);
});

it("uses a thumb that shows in dark mode and in both high-contrast modes", async () => {
  install();
  const el = scroller();
  const root = document.documentElement;
  const before = { dark: root.classList.contains("dark"), hc: root.getAttribute("data-high-contrast") };
  cleanup.push(() => {
    root.classList.toggle("dark", before.dark);
    if (before.hc === null) root.removeAttribute("data-high-contrast"); else root.setAttribute("data-high-contrast", before.hc);
  });
  await userEvent.hover(el);
  await expect.poll(() => thumb(el)).toBe(SHOWN);
  root.classList.add("dark");
  await expect.poll(() => thumb(el)).toBe("rgba(255, 255, 255, 0.36) rgba(0, 0, 0, 0)");
  root.setAttribute("data-high-contrast", "true");
  await expect.poll(() => thumb(el)).toBe("rgba(255, 255, 255, 0.6) rgba(0, 0, 0, 0)");
  root.classList.remove("dark");
  await expect.poll(() => thumb(el)).toBe("rgb(143, 143, 143) rgba(0, 0, 0, 0)");
});

it("finds a container that becomes scrollable after the pointer first entered it", async () => {
  install();
  const el = scroller({ overflowY: "hidden", overflowX: "hidden" });
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_AREA_ATTRIBUTE)).toBe(false);
  await userEvent.hover(document.querySelector("button")!);
  el.style.overflowY = "auto";
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_AREA_ATTRIBUTE)).toBe(true);
});
