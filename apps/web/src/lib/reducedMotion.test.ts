// @vitest-environment jsdom
import { afterEach, expect, it } from "vitest";
import { prefersReducedMotion } from "./reducedMotion.ts";

function system(reduce: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: (query: string) => ({ matches: reduce && query === "(prefers-reduced-motion: reduce)" }),
  });
}

afterEach(() => {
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
