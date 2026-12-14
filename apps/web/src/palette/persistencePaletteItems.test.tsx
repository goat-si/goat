// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { bindPersistenceTarget } from "../ui-state/persistenceTarget.ts";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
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
});

it("keeps persistence bound to the thread that opened the palette", async () => {
  act(() => root.render(<V1CommandPalette
    browse={vi.fn()} openProjectFolder={vi.fn()} cards={() => ({})}
    openThread={vi.fn()} openNewThread={vi.fn()} openBot={vi.fn()}
    projectsUnavailable={() => null} searcher={null} connected bots={[]}
  />));
  const pane = document.createElement("div");
  pane.dataset.threadMain = "";
  const trigger = document.createElement("button");
  const click = vi.fn();
  bindPersistenceTarget("thread", { enabled: false, supported: true, disabled: false, toggle: click })(pane);
  pane.append(trigger);
  container.append(pane);
  trigger.focus();
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true })); });
  const palette = document.querySelector('[data-testid="command-palette"]')!;
  const input = palette.querySelector("input")!;
  await act(async () => {
    input.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, ">Persistence mode");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const option = [...palette.querySelectorAll<HTMLElement>('[role="option"]')].find((row) => row.textContent?.includes("Persistence mode"));
  expect(option).toBeDefined();
  await act(async () => option!.click());
  expect(click).toHaveBeenCalledTimes(1);
});
