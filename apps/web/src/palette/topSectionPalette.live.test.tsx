// @vitest-environment jsdom
// #7001 through the real palette. Its modal marks everything outside itself aria-hidden and it lists its items again on
// every keystroke, so the sections must still count as on screen then.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
import { readTopSections } from "../sidebar/topSections.ts";
import { clearPalettePortStateForTests } from "./palettePort.ts";
import { V1CommandPalette } from "./V1CommandPalette.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.useFakeTimers();
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
  const height = (el: Element) => el.classList.contains("overflow-x-hidden") ? 800 : 36;
  for (const name of ["clientHeight", "offsetHeight"]) {
    Object.defineProperty(HTMLElement.prototype, name, { configurable: true, get() { return height(this); } });
  }
  for (const name of ["clientWidth", "offsetWidth"]) {
    Object.defineProperty(HTMLElement.prototype, name, { configurable: true, value: 520 });
  }
  HTMLElement.prototype.getBoundingClientRect = function () { return new DOMRect(0, 0, 520, height(this)); };
  HTMLElement.prototype.scrollIntoView ??= vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    private readonly update: ResizeObserverCallback;
    constructor(update: ResizeObserverCallback) { this.update = update; }
    observe(target: Element) {
      const size = [{ blockSize: height(target), inlineSize: 520 }];
      this.update([{ target, contentRect: target.getBoundingClientRect(), borderBoxSize: size,
        contentBoxSize: size, devicePixelContentBoxSize: size }], this);
    }
    unobserve() {}
    disconnect() {}
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  clearPalettePortStateForTests();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.clear();
  readTopSections();
});

it("still finds Collapse all sections after typing, and folds every section", async () => {
  setWebLocaleForTest("en");
  localStorage.setItem("goat2:sidebar:top-sections:v1", JSON.stringify({ hideInProjects: false, sections: [
    { id: "a", title: "A", collapsed: true, members: [] }, { id: "b", title: "B", collapsed: false, members: [] },
  ] }));
  act(() => root.render(<><button data-top-toggle-all="collapse" /><V1CommandPalette
    browse={vi.fn()} openProjectFolder={vi.fn()} cards={() => ({})}
    openThread={vi.fn()} openNewThread={vi.fn()} openBot={vi.fn()}
    projectsUnavailable={() => null} searcher={null} connected bots={[]}
  /></>));
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true })); });
  const palette = document.querySelector('[data-testid="command-palette"]')!;
  const input = palette.querySelector("input")!;
  for (const query of [">coll", ">collapse all"]) {
    await act(async () => {
      input.focus();
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  expect(container.closest('[aria-hidden="true"]') ?? container.querySelector('[aria-hidden="true"]'), "the modal hides the app").not.toBeNull();
  const option = [...palette.querySelectorAll<HTMLElement>('[role="option"]')].find((row) => row.textContent?.includes("Collapse all sections"));
  expect(option).toBeDefined();
  await act(async () => option!.click());
  expect(readTopSections().sections.map((section) => section.collapsed)).toEqual([true, true]);
});
