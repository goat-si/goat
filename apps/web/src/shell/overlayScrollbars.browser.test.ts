import { afterEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import { installOverlayScrollbars, SCROLL_HOVER_ATTRIBUTE, SCROLLING_ATTRIBUTE } from "./overlayScrollbars.ts";

const cleanup: Array<() => void> = [];
afterEach(() => { for (const fn of cleanup.splice(0)) fn(); });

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
