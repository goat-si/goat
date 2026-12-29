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
  localStorage.clear(); width = 1440; close = vi.fn(); onSwitch.mockReset(); onOpenFull.mockReset();
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => ({ width } as DOMRect));
  globalThis.ResizeObserver = class { constructor(callback: ResizeObserverCallback) { notifyResize = () => callback([{ target: observed, contentRect: { width, height: 1 } } as ResizeObserverEntry], this as unknown as ResizeObserver); } observe(element: Element) { observed = element; } disconnect() {} unobserve() {} } as unknown as typeof ResizeObserver;
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); globalThis.ResizeObserver = originalObserver; vi.restoreAllMocks(); });
function render() { act(() => root.render(<SplitThreadLayout split title="Docs pass" onSwitch={onSwitch} onOpenFull={onOpenFull} onClose={close} chat={<input aria-label="draft" defaultValue="kept" />} panel={<div><input aria-label="reply" /><div role="dialog"><button>Inner</button></div></div>} />)); }
const onSwitch = vi.fn(), onOpenFull = vi.fn();
const action = (name: string) => host.querySelector<HTMLButtonElement>('[data-split-action="' + name + '"]')!;
const now = () => host.querySelector('[role="separator"]')?.getAttribute("aria-valuenow");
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
  it("supports the width menu with keyboard focus and restores the trigger", () => {
    render(); const trigger = action("width");
    act(() => trigger.click());
    expect(document.activeElement?.getAttribute("data-split-width")).toBe("half");
    key(document.activeElement!, "ArrowDown"); expect(document.activeElement?.getAttribute("data-split-width")).toBe("400");
    key(document.activeElement!, "Escape"); expect(document.activeElement).toBe(trigger); expect(close).not.toHaveBeenCalled();
    act(() => trigger.click());
    act(() => host.querySelector<HTMLButtonElement>('[data-split-width="720"]')!.click());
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
  it("draws one header for the pane, inside the split marker, with an SVG close", () => {
    render();
    expect(host.querySelectorAll("header")).toHaveLength(1);
    const pane = host.querySelector("[data-split-thread-pane]")!;
    expect(pane.id).toBe("bot-home-split-thread-pane");
    expect(pane.querySelector("header")?.textContent).toBe("Docs pass");
    expect(action("close").querySelector("svg")).not.toBeNull();
    expect(host.textContent).not.toContain("\u00d7");
    act(() => action("switch").click());
    act(() => action("full").click());
    expect(onSwitch).toHaveBeenCalledOnce();
    expect(onOpenFull).toHaveBeenCalledOnce();
  });
  it("drops the second click of a double-click on Close", () => {
    render();
    for (const detail of [1, 2]) act(() => { action("close").dispatchEvent(new MouseEvent("click", { bubbles: true, detail })); });
    expect(close).toHaveBeenCalledOnce();
  });
  it("marks the side in use by pointer and by focus, and dims the other side's actions", () => {
    render();
    const main = host.querySelector("[data-split-main]")!, panel = host.querySelector("[data-split-panel]")!;
    const marks = () => [main.getAttribute("data-pane-focused"), panel.getAttribute("data-pane-focused"), host.querySelector(".goat2-pane-dot")?.getAttribute("data-on"), host.querySelector(".goat2-pane-actions")?.getAttribute("data-quiet")];
    expect(marks()).toEqual(["false", "true", "true", null]);
    act(() => { main.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })); });
    expect(marks()).toEqual(["true", "false", "false", "true"]);
    act(() => host.querySelector<HTMLInputElement>('[aria-label="reply"]')!.focus());
    expect(marks()).toEqual(["false", "true", "true", null]);
  });
  it("evens the split to half of the window, which then follows the window", () => {
    render();
    act(() => { host.querySelector('[role="separator"]')!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    expect(now()).toBe("720");
    expect(localStorage.getItem("goat2.botHome.splitThreadPane.width")).toBe("half");
    width = 1200; act(() => notifyResize());
    expect(now()).toBe("600");
  });
  it("moves the keyboard between the two sides and evens them with the pane chords", () => {
    render();
    const mod = navigator.platform.startsWith("Mac") ? { metaKey: true } : { ctrlKey: true };
    key(document.body, "ArrowLeft", { ...mod, altKey: true, code: "ArrowLeft" });
    expect(document.activeElement?.getAttribute("aria-label")).toBe("draft");
    key(document.body, "ArrowRight", { ...mod, altKey: true, code: "ArrowRight" });
    expect(host.querySelector("[data-split-thread-pane]")!.contains(document.activeElement)).toBe(true);
    key(document.body, "+", { ...mod, shiftKey: true, code: "Equal" });
    expect(now()).toBe("720");
  });
  it("collapses data-split-main to 0 without unmounting chat when chatAway is true", () => {
    act(() => root.render(<SplitThreadLayout split={false} chatAway onClose={close} chat={<input aria-label="draft" defaultValue="kept" />} panel={<div data-panel="" />} />));
    const main = host.querySelector<HTMLElement>("[data-split-main]")!;
    const input = host.querySelector<HTMLInputElement>('input[aria-label="draft"]')!;
    expect(input.value).toBe("kept");
    expect(main.getAttribute("data-chat-column-maximized-away")).toBe("true");
    expect(main.hasAttribute("inert")).toBe(true);
    expect(main.style.flexGrow).toBe("0");
    expect(main.style.flexShrink).toBe("0");
    expect(main.style.width).toBe("0px");
    act(() => root.render(<SplitThreadLayout split={false} chatAway={false} onClose={close} chat={<input aria-label="draft" defaultValue="kept" />} panel={<div data-panel="" />} />));
    expect(host.querySelector<HTMLInputElement>('input[aria-label="draft"]')).toBe(input);
    expect(main.getAttribute("data-chat-column-maximized-away")).toBeNull();
    expect(main.hasAttribute("inert")).toBe(false);
    expect(main.style.width).toBe("");
  });
});
