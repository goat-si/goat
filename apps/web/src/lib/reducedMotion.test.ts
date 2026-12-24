// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { prefersReducedMotion, subscribePrefersReducedMotion } from "./reducedMotion.ts";

function system(reduce: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: (query: string) => ({ matches: reduce && query === "(prefers-reduced-motion: reduce)" }),
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.documentElement.removeAttribute("data-reduced-motion");
  Reflect.deleteProperty(window, "matchMedia");
});

it("is false when neither the system nor the app asks for less motion", () => {
  system(false);
  expect(prefersReducedMotion()).toBe(false);
});

it("follows the system setting", () => {
  system(true);
  expect(prefersReducedMotion()).toBe(true);
});

// "Jump to latest" passes this to scrollTo, which no CSS rule can stop.
it("follows the app's own Reduce motion switch", () => {
  system(false);
  document.documentElement.setAttribute("data-reduced-motion", "true");
  expect(prefersReducedMotion()).toBe(true);
  document.documentElement.removeAttribute("data-reduced-motion");
  expect(prefersReducedMotion()).toBe(false);
});

it("asks the system when the document has no root element, and only counts the app's switch as off", () => {
  vi.stubGlobal("document", {});
  system(false);
  expect(prefersReducedMotion()).toBe(false);
  system(true);
  expect(prefersReducedMotion()).toBe(true);
});

it("subscribes without a root element and still hears the system", () => {
  vi.stubGlobal("document", {});
  const query = Object.assign(new EventTarget(), { matches: false });
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => query });
  const changed = vi.fn();
  const stop = subscribePrefersReducedMotion(changed);
  query.dispatchEvent(new Event("change"));
  expect(changed).toHaveBeenCalledTimes(1);
  stop();
  query.dispatchEvent(new Event("change"));
  expect(changed).toHaveBeenCalledTimes(1);
});

it("calls back when the app's own switch changes, until it is stopped", async () => {
  system(false);
  const changed = vi.fn();
  const stop = subscribePrefersReducedMotion(changed);
  document.documentElement.setAttribute("data-reduced-motion", "true");
  await vi.waitFor(() => expect(changed).toHaveBeenCalledTimes(1));
  stop();
  document.documentElement.removeAttribute("data-reduced-motion");
  await Promise.resolve();
  expect(changed).toHaveBeenCalledTimes(1);
});
