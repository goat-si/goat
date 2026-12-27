// @vitest-environment jsdom
// The running rows' shared spinner timer: it turns in a window the person uses, and draws nothing once an unfocused
// window has come to rest or motion is reduced.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { observeSidebarSpinner } from "./sidebarSpinner.ts";

const root = document.documentElement;
let focused = true;
let stop: (() => void) | undefined;
let ring: SVGSVGElement;
const setFocus = (next: boolean) => { focused = next; window.dispatchEvent(new Event(next ? "focus" : "blur")); };
const attribute = async (name: string, value: string | null) => {
  if (value === null) root.removeAttribute(name); else root.setAttribute(name, value);
  await vi.advanceTimersByTimeAsync(0);
};
/** Different angles written over a second. */
const turns = async () => {
  const seen = new Set<string>();
  for (let n = 0; n < 10; n++) { seen.add(ring.style.getPropertyValue("rotate")); await vi.advanceTimersByTimeAsync(100); }
  return seen.size;
};

beforeEach(() => {
  vi.useFakeTimers();
  focused = true;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("IntersectionObserver", class {
    private readonly report: (entries: object[], source: object) => void;
    constructor(report: (entries: object[], source: object) => void) { this.report = report; }
    observe(target: Element) { queueMicrotask(() => this.report([{ target, isIntersecting: true }], this)); }
    unobserve() {}
    disconnect() {}
  });
  ring = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  stop = observeSidebarSpinner(ring);
});
afterEach(() => {
  stop?.();
  root.removeAttribute("data-motion-rest");
  root.removeAttribute("data-reduced-motion");
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the running rows' spinner", () => {
  it("stops on idle rest even in an unfocused window, with no timer left, and turns again when rest clears", async () => {
    await vi.advanceTimersByTimeAsync(0);
    expect(await turns()).toBeGreaterThan(5);
    setFocus(false);
    expect(await turns()).toBeGreaterThan(5);
    await attribute("data-motion-rest", "true");
    expect(await turns()).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
    setFocus(true);
    await attribute("data-motion-rest", null);
    expect(await turns()).toBeGreaterThan(5);
  });

  it("stops on idle rest even in the focused window (zero timers), and stops when document.hidden is true", async () => {
    await attribute("data-motion-rest", "true");
    expect(await turns()).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
    await attribute("data-motion-rest", null);
    expect(await turns()).toBeGreaterThan(5);

    const hiddenSpy = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(await turns()).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
    hiddenSpy.mockRestore();
  });

  it("stands still upright with Reduce motion on in Settings", async () => {
    await vi.advanceTimersByTimeAsync(300);
    await attribute("data-reduced-motion", "true");
    expect(ring.style.getPropertyValue("rotate")).toBe("");
    expect(await turns()).toBe(1);
    await attribute("data-reduced-motion", null);
    expect(await turns()).toBeGreaterThan(5);
  });
});
