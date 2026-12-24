import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import { installOverlayScrollbars, SCROLL_HOVER_ATTRIBUTE, SCROLLBAR_HIDE_DELAY_MS, SCROLLING_ATTRIBUTE } from "./overlayScrollbars.ts";

// The marks and computed styles that hide and show scrollbars (app.css + overlayScrollbars.ts).
// e2e/overlay-scrollbars.spec.ts checks the painted pixels of the platform bar and of GOAT 1's 6px bar.
const cleanup: Array<() => void> = [];
afterEach(() => { for (const fn of cleanup.splice(0)) fn(); });

const HIDDEN = "rgba(0, 0, 0, 0) rgba(0, 0, 0, 0)";

function scroller(style: Partial<CSSStyleDeclaration> = {}, parent: HTMLElement = document.body): HTMLElement {
  const el = document.createElement("div");
  el.tabIndex = 0;
  Object.assign(el.style, { height: "120px", width: "200px", overflowY: "auto" }, style);
  const content = document.createElement("div");
  content.style.height = "2000px";
  el.append(content);
  parent.append(el);
  cleanup.push(() => el.remove());
  return el;
}

function awayButton(): HTMLButtonElement {
  const away = document.createElement("button");
  away.textContent = "away";
  document.body.append(away);
  cleanup.push(() => away.remove());
  return away;
}

const install = () => cleanup.push(installOverlayScrollbars());
const color = (el: Element) => getComputedStyle(el).scrollbarColor;
/** The scrollbar-color of a list whose thumb shows. appearance/scrollbarContrast.browser.test.tsx checks the token's contrast. */
const shownThumb = (boundary: Element) => {
  const probe = document.createElement("div");
  probe.style.scrollbarColor = "var(--app-scrollbar-thumb) transparent";
  boundary.append(probe);
  const shown = color(probe);
  probe.remove();
  expect(shown).not.toBe(HIDDEN);
  return shown;
};

it("hides a platform scrollbar at rest and brings the same bar back while the pointer is inside", async () => {
  install();
  const el = scroller();
  const away = awayButton();
  expect(color(el)).toBe(HIDDEN);
  const width = el.clientWidth;
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  expect(color(el)).toBe("auto");
  expect(getComputedStyle(el).scrollbarWidth, "width untouched").toBe("auto");
  expect(el.clientWidth, "the gutter keeps its width").toBe(width);
  await userEvent.hover(away);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
  expect(color(el)).toBe(HIDDEN);
});

it("marks only scroll containers, and every one that holds the pointer", async () => {
  install();
  const outer = scroller({ height: "300px" });
  const inner = scroller({}, outer.firstElementChild as HTMLElement);
  await userEvent.hover(inner);
  expect(inner.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  expect(outer.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  expect(document.querySelectorAll(`[${SCROLL_HOVER_ATTRIBUTE}]`).length).toBe(2);
});

it("shows the bar while the container scrolls from the keyboard and hides it after the delay", async () => {
  install();
  const el = scroller();
  await userEvent.hover(awayButton());
  el.focus();
  const start = performance.now();
  await userEvent.keyboard("{PageDown}");
  await expect.poll(() => el.scrollTop).toBeGreaterThan(0);
  // Chromium dispatches the scroll event on the next frame after scrollTop moved.
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  expect(color(el)).toBe("auto");
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE), { timeout: 3000 }).toBe(false);
  expect(performance.now() - start).toBeGreaterThanOrEqual(SCROLLBAR_HIDE_DELAY_MS - 50);
  expect(color(el)).toBe(HIDDEN);
});

it("keeps the bar while scroll events keep coming", async () => {
  // Fake only setTimeout/clearTimeout so Chromium still dispatches real scroll events while the hide timer is
  // advanced deterministically without wall-clock races under parallel CI load.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  cleanup.push(() => vi.useRealTimers());
  install();
  const el = scroller();
  const scrollAndWait = async () => {
    const scrolled = new Promise<void>((resolve) => {
      el.addEventListener("scroll", () => resolve(), { once: true });
    });
    el.scrollTop += 10;
    await scrolled;
  };

  // Three real scroll events spaced by half the hide delay keep the bar past 1.5x SCROLLBAR_HIDE_DELAY_MS
  // (and right up to 1ms before the final hide deadline), proving each scroll resets the hide timer.
  await scrollAndWait();
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  vi.advanceTimersByTime(SCROLLBAR_HIDE_DELAY_MS / 2);
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);

  await scrollAndWait();
  vi.advanceTimersByTime(SCROLLBAR_HIDE_DELAY_MS / 2);
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);

  await scrollAndWait();
  vi.advanceTimersByTime(SCROLLBAR_HIDE_DELAY_MS - 1);
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);

  vi.advanceTimersByTime(1);
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(false);
});

it("leaves GOAT 1 subtrees, shadow-DOM views and hidden scrollbars as they were", () => {
  install();
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  document.body.append(boundary);
  cleanup.push(() => boundary.remove());
  // Inside a GOAT 1 boundary scrollbar-color stays auto, so GOAT 1's ::-webkit-scrollbar rules keep drawing the bar.
  expect(color(scroller({}, boundary))).toBe("auto");
  const diffs = document.createElement("diffs-container");
  document.body.append(diffs);
  cleanup.push(() => diffs.remove());
  expect(color(diffs)).toBe("auto");
  expect(getComputedStyle(scroller({ scrollbarWidth: "none" })).scrollbarWidth).toBe("none");
  const rail = scroller();
  rail.setAttribute("data-rail-nav-scroll", "");
  expect(getComputedStyle(rail).scrollbarWidth).toBe("none");
});

it("finds a container that becomes scrollable after the pointer first entered it", async () => {
  install();
  const el = scroller({ overflowY: "hidden", overflowX: "hidden" });
  const away = awayButton();
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
  await userEvent.hover(away);
  el.style.overflowY = "auto";
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
});

it("removes its listeners and marks when uninstalled", async () => {
  const uninstall = installOverlayScrollbars();
  const el = scroller();
  await userEvent.hover(el);
  el.scrollTop = 50;
  await expect.poll(() => el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  uninstall();
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(false);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
  el.scrollTop = 100;
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(el.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(false);
});

it("shows the terminal's scrollbar while its scrollback keys scroll it", async () => {
  install();
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  const mount = document.createElement("div");
  const input = document.createElement("textarea");
  input.className = "goat-ghostty-input";
  const bar = document.createElement("div");
  bar.setAttribute("role", "scrollbar");
  mount.append(document.createElement("canvas"), input, bar);
  boundary.append(mount);
  document.body.append(boundary);
  cleanup.push(() => boundary.remove());
  await userEvent.hover(awayButton());
  expect(getComputedStyle(bar).opacity).toBe("0");
  input.focus();
  await userEvent.keyboard("{Shift>}{PageUp}{/Shift}");
  expect(mount.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  expect(getComputedStyle(bar).opacity).toBe("1");
  await expect.poll(() => getComputedStyle(bar).opacity, { timeout: 3000 }).toBe("0");
  await userEvent.keyboard("{PageUp}");
  expect(mount.hasAttribute(SCROLLING_ATTRIBUTE), "plain PageUp goes to the program").toBe(false);
});

it("keeps a scrollbar-on-hover list's children at one scrollbar-color while focus is inside it, as on hover", async () => {
  install();
  const away = awayButton();
  // The utility only exists inside GOAT 1 boundaries (the lift scopes v1 index.css to :where([data-v1])).
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  document.body.append(boundary);
  cleanup.push(() => boundary.remove());
  const list = scroller({}, boundary);
  list.classList.add("scrollbar-on-hover");
  const row = list.firstElementChild as HTMLElement;
  const field = document.createElement("input");
  row.append(field);
  const nested = scroller({ height: "40px" }, list);
  nested.classList.add("scrollbar-on-hover");
  const thumb = shownThumb(boundary);
  const children = () => [color(row), color(field), color(nested)];

  await userEvent.hover(away);
  expect(color(list)).toBe(HIDDEN);
  const atRest = children();
  expect(atRest).toEqual(["auto", "auto", HIDDEN]);

  field.focus();
  expect(color(list), "focus inside shows the utility's thumb").toBe(thumb);
  expect(children(), "direct child, its descendant and a nested list keep their value with focus inside").toEqual(atRest);
  field.blur();

  await userEvent.hover(row);
  expect(color(list)).toBe(thumb);
  expect(children(), "and while the list is hovered").toEqual(atRest);
});

it("shows a GOAT 1 scrollbar-on-hover list's bar while it scrolls with the pointer elsewhere", async () => {
  install();
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  document.body.append(boundary);
  cleanup.push(() => boundary.remove());
  const list = scroller({}, boundary);
  list.classList.add("scrollbar-on-hover");
  await userEvent.hover(awayButton());
  expect(color(list)).toBe(HIDDEN);
  list.scrollTop = 80;
  await expect.poll(() => list.hasAttribute(SCROLLING_ATTRIBUTE)).toBe(true);
  expect(color(list)).toBe(shownThumb(boundary));
  await expect.poll(() => color(list), { timeout: 3000 }).toBe(HIDDEN);
});

it("clears stuck scroll-hover on window blur, document pointerleave, pointercancel, and missed pointerover", async () => {
  install();
  const el = scroller();
  const away = awayButton();

  // Window blur clears hover without needing pointerout.
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  window.dispatchEvent(new Event("blur"));
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  // documentElement pointerleave clears hover (e.g. exiting via Electron drag titlebar / window edge).
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  document.documentElement.dispatchEvent(new PointerEvent("pointerleave", { bubbles: false }));
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  // pointercancel clears hover (e.g. cancelled native drag / gesture).
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  el.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true }));
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  // Missed pointerover (e.g. releasing a native scrollbar thumb drag over another pane) heals on pointerup/pointermove.
  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  away.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  await userEvent.hover(el);
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  away.dispatchEvent(new PointerEvent("pointermove", { bubbles: true }));
  expect(el.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);

  // Disconnecting a hovered scroll container clears its attribute on the next pointer activity.
  const transient = scroller();
  await userEvent.hover(transient);
  expect(transient.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  transient.remove();
  away.dispatchEvent(new PointerEvent("pointermove", { bubbles: true }));
  expect(transient.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
});

it("applies v1 6px webkit scrollbar styling (not classic platform bar) when a [data-v1] boundary scrolls directly", async () => {
  install();
  const boundary = scroller();
  boundary.setAttribute("data-v1", "");
  const away = awayButton();
  await userEvent.hover(away);
  // scrollbar-color stays auto on [data-v1] itself so ::-webkit-scrollbar rules stay active (6px gutter max).
  expect(color(boundary)).toBe("auto");
  expect(boundary.offsetWidth - boundary.clientWidth).toBeLessThanOrEqual(6);
  await userEvent.hover(boundary);
  expect(boundary.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(true);
  await userEvent.hover(away);
  expect(boundary.hasAttribute(SCROLL_HOVER_ATTRIBUTE)).toBe(false);
});

it("contains scrollbar-color inheritance so hover/scroll toggles do not restyle child subtrees or embedded iframes", async () => {
  install();
  const away = awayButton();

  // 1. GOAT 2 scroller (outside [data-v1]): direct child & nested descendants stay transparent transparent,
  //    and an embedded iframe stays auto at rest and during hover (never inherits ancestor scrollbar-color).
  const hostScroller = scroller();
  const hostChild = hostScroller.firstElementChild as HTMLElement;
  const hostGrandchild = document.createElement("span");
  hostGrandchild.textContent = "row";
  hostChild.append(hostGrandchild);
  const frame = document.createElement("iframe");
  frame.style.height = "60px";
  frame.style.width = "100px";
  hostScroller.prepend(frame);

  await userEvent.hover(away);
  expect(color(hostScroller)).toBe(HIDDEN);
  expect(color(hostChild)).toBe(HIDDEN);
  expect(color(hostGrandchild)).toBe(HIDDEN);
  expect(color(frame), "iframe must stay auto at rest instead of inheriting transparent scrollbar-color").toBe("auto");

  await userEvent.hover(hostScroller);
  expect(color(hostScroller)).toBe("auto");
  expect(color(hostChild), "direct child of GOAT 2 scroller must keep rest scrollbar-color").toBe(HIDDEN);
  expect(color(hostGrandchild), "grandchild of GOAT 2 scroller must keep rest scrollbar-color").toBe(HIDDEN);
  expect(color(frame), "iframe must remain auto when ancestor scroller toggles hover").toBe("auto");

  // 2. [data-v1] .scrollbar-on-hover: direct child & grandchild stay auto (preserving v1 6px ::-webkit-scrollbar)
  //    across hover and focus toggles, while a nested .scrollbar-on-hover keeps its own hidden bar at rest.
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  document.body.append(boundary);
  cleanup.push(() => boundary.remove());
  const v1List = scroller({}, boundary);
  v1List.classList.add("scrollbar-on-hover");
  const v1Child = v1List.firstElementChild as HTMLElement;
  const v1Grandchild = document.createElement("span");
  v1Grandchild.textContent = "item";
  v1Child.append(v1Grandchild);
  const nestedHoverList = scroller({ height: "40px" }, v1List);
  nestedHoverList.classList.add("scrollbar-on-hover");

  await userEvent.hover(away);
  expect(color(v1List)).toBe(HIDDEN);
  expect(color(v1Child)).toBe("auto");
  expect(color(v1Grandchild)).toBe("auto");
  expect(color(nestedHoverList)).toBe(HIDDEN);

  await userEvent.hover(v1Grandchild);
  expect(color(v1List)).toBe(shownThumb(boundary));
  expect(color(v1Child), "direct child of .scrollbar-on-hover must stay auto on hover").toBe("auto");
  expect(color(v1Grandchild), "grandchild of .scrollbar-on-hover must stay auto on hover").toBe("auto");
  expect(color(nestedHoverList), "nested .scrollbar-on-hover stays hidden when pointer is on sibling").toBe(HIDDEN);

  // 3. [data-v1] .chat-markdown pre keeps <code> and nested token spans at auto across rest and hover.
  const prose = document.createElement("div");
  prose.className = "chat-markdown";
  const pre = document.createElement("pre");
  pre.style.height = "60px";
  pre.style.width = "120px";
  pre.style.overflowX = "auto";
  const code = document.createElement("code");
  const token = document.createElement("span");
  token.textContent = "x".repeat(400);
  code.append(token);
  pre.append(code);
  prose.append(pre);
  boundary.append(prose);

  await userEvent.hover(away);
  expect(color(pre)).toBe(HIDDEN);
  expect(color(code)).toBe("auto");
  expect(color(token)).toBe("auto");
  await userEvent.hover(pre);
  expect(color(code)).toBe("auto");
  expect(color(token)).toBe("auto");
});
