// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SplitThreadLayout } from "./SplitThreadLayout.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let width = 1440;
let notifyResize: () => void;
let observed: Element;
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let close: ReturnType<typeof vi.fn<() => void>>;
const originalObserver = globalThis.ResizeObserver;

beforeEach(() => {
  localStorage.clear(); width = 1440; close = vi.fn(); onSwitch.mockReset(); onOpenFull.mockReset();
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => ({ width } as DOMRect));
  globalThis.ResizeObserver = class { constructor(callback: ResizeObserverCallback) { notifyResize = () => callback([{ target: observed, contentRect: { width, height: 1 } } as ResizeObserverEntry], this as unknown as ResizeObserver); } observe(element: Element) { observed = element; } disconnect() {} unobserve() {} } as unknown as typeof ResizeObserver;
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); globalThis.ResizeObserver = originalObserver; vi.restoreAllMocks(); });
function render() { act(() => root.render(<SplitThreadLayout split title="Docs pass" onSwitch={onSwitch} onOpenFull={onOpenFull} onClose={close} chat={<input aria-label="draft" defaultValue="kept" />} panel={<div><input aria-label="reply" /><div role="dialog"><button>Inner</button></div></div>} />)); }
const onSwitch = vi.fn(), onOpenFull = vi.fn();
const action = (name: string) => host.querySelector<HTMLButtonElement>('[data-split-action="' + name + '"]')!;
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
    key(divider, "Enter"); expect(divider.getAttribute("aria-valuenow")).toBe("500");
    act(() => root.unmount()); root = createRoot(host); render();
    expect(host.querySelector('[role="separator"]')?.getAttribute("aria-valuenow")).toBe("500");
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
  it("drops the second click of a double-click on Close", () => {
    render();
    for (const detail of [1, 2]) act(() => { action("close").dispatchEvent(new MouseEvent("click", { bubbles: true, detail })); });
    expect(close).toHaveBeenCalledOnce();
  });
});
