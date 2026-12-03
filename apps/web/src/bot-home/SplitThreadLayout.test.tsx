// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SplitThreadLayout } from "./SplitThreadLayout.tsx";
import { restoreSplitFocus } from "./splitFocus.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let width = 1440;
let notifyResize: () => void;
let observed: Element;
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let close: ReturnType<typeof vi.fn<() => void>>;
const originalObserver = globalThis.ResizeObserver;

beforeEach(() => {
  localStorage.clear(); width = 1440; close = vi.fn();
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => ({ width } as DOMRect));
  globalThis.ResizeObserver = class { constructor(callback: ResizeObserverCallback) { notifyResize = () => callback([{ target: observed, contentRect: { width, height: 1 } } as ResizeObserverEntry], this as unknown as ResizeObserver); } observe(element: Element) { observed = element; } disconnect() {} unobserve() {} } as unknown as typeof ResizeObserver;
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); globalThis.ResizeObserver = originalObserver; vi.restoreAllMocks(); });
function render() { act(() => root.render(<SplitThreadLayout split onClose={close} chat={<input aria-label="draft" defaultValue="kept" />} panel={<section role="complementary"><button>Close</button><div role="dialog"><button>Inner</button></div></section>} />)); }
function key(node: Element, key: string, extra: KeyboardEventInit = {}) { act(() => node.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...extra }))); }

describe("split thread layout", () => {
  it("resizes with keyboard, clamps to container and persists a choice", () => {
    render(); const divider = host.querySelector('[role="separator"]')!;
    expect(divider.getAttribute("aria-valuenow")).toBe("560");
    expect(divider.getAttribute("aria-controls")).toBe("bot-home-split-thread-pane");
    key(divider, "ArrowLeft", { shiftKey: true });
    expect(divider.getAttribute("aria-valuenow")).toBe("624");
    expect(localStorage.getItem("goat2.botHome.splitThreadPane.width")).toBe("624");
    key(divider, "End"); expect(divider.getAttribute("aria-valuenow")).toBe("960");
    width = 1000; act(() => notifyResize()); expect(divider.getAttribute("aria-valuenow")).toBe("520");
    key(divider, "Home"); expect(divider.getAttribute("aria-valuenow")).toBe("400");
    key(divider, "Enter"); expect(divider.getAttribute("aria-valuenow")).toBe("520");
    act(() => root.unmount()); root = createRoot(host); render();
    expect(host.querySelector('[role="separator"]')?.getAttribute("aria-valuenow")).toBe("520");
  });
  it("takes over below 880 without unmounting the main draft and returns on Back", () => {
    render(); const input = host.querySelector<HTMLInputElement>('input')!;
    input.value = "my draft"; width = 879; act(() => notifyResize());
    expect(host.querySelector('[role="separator"]')).toBeNull();
    expect(host.querySelector('[data-split-main]')?.hasAttribute("inert")).toBe(true);
    expect(host.querySelector('input')).toBe(input); expect(input.value).toBe("my draft");
    act(() => Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Back")!.click());
    expect(close).toHaveBeenCalledOnce();
  });
  it("lets inner layers and composition handle Escape before closing", () => {
    render(); const inner = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Inner")!;
    key(inner, "Escape"); expect(close).not.toHaveBeenCalled();
    const divider = host.querySelector('[role="separator"]')!;
    key(divider, "Escape", { isComposing: true }); expect(close).not.toHaveBeenCalled();
    key(divider, "Escape"); expect(close).toHaveBeenCalledOnce();
  });
  it("supports the width menu with keyboard focus and restores the trigger", () => {
    render(); const trigger = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Pane width")!;
    act(() => trigger.click());
    expect(document.activeElement?.textContent).toBe("Narrow");
    key(document.activeElement!, "ArrowDown"); expect(document.activeElement?.textContent).toBe("Default");
    key(document.activeElement!, "Escape"); expect(document.activeElement).toBe(trigger); expect(close).not.toHaveBeenCalled();
    act(() => trigger.click());
    act(() => Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Wide")!.click());
    expect(host.querySelector('[role="separator"]')?.getAttribute("aria-valuenow")).toBe("720");
    expect(document.activeElement).toBe(trigger);
  });
  it("returns focus to the opener, originating message row, then main composer", () => {
    render();
    const opener = document.createElement("button"); opener.dataset.splitOpener = ""; host.append(opener);
    const timeline = document.createElement("div"); timeline.dataset.botTimeline = "bot";
    const row = document.createElement("div"); row.dataset.messageId = "origin"; timeline.append(row); host.append(timeline);
    const composer = host.querySelector<HTMLInputElement>('input')!; composer.dataset.testid = "composer-editor";
    restoreSplitFocus("origin"); expect(document.activeElement).toBe(opener);
    opener.remove(); restoreSplitFocus("origin"); expect(document.activeElement).toBe(row);
    row.remove(); restoreSplitFocus("origin"); expect(document.activeElement).toBe(composer);
  });
  it("closes the narrow pane with Escape and Back", () => {
    width = 879; render();
    key(host.querySelector('[role="complementary"]')!, "Escape"); expect(close).toHaveBeenCalledTimes(1);
    act(() => Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Back")!.click());
    expect(close).toHaveBeenCalledTimes(2);
  });
});
