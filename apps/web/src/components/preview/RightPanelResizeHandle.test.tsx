// @vitest-environment jsdom
// The right panel's left-edge handle (thread view and the bot's document / artifact panel, owner 2026-12-12): a labeled
// separator that resizes from the keyboard as well as the pointer, resets on double-click, and keeps the width per device.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { useResizableWidth } from "~/hooks/useResizableWidth";
import { RightPanelResizeHandle } from "./RightPanelResizeHandle";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = "goat2.test.right-panel-width";
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; localStorage.clear(); });

function Panel() {
  const { width, handlers } = useResizableWidth({ storageKey: KEY, defaultWidth: 540, minWidth: 320, maxWidth: 800, edge: "left" });
  return <div data-panel="" data-width={width} style={{ position: "relative" }}><RightPanelResizeHandle handlers={handlers} /></div>;
}

function mount() {
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  act(() => root.render(<Panel />));
  cleanup = () => { act(() => root.unmount()); node.remove(); };
  return {
    handle: () => node.querySelector<HTMLElement>('[role="separator"]')!,
    width: () => Number(node.querySelector("[data-panel]")!.getAttribute("data-width")),
  };
}
const key = (el: HTMLElement, k: string, shiftKey = false) => act(() => { el.dispatchEvent(new KeyboardEvent("keydown", { key: k, shiftKey, bubbles: true, cancelable: true })); });

it("is a focusable, labeled separator that names its width and bounds", () => {
  const { handle } = mount();
  expect(handle().getAttribute("aria-label")).toBe("Resize panel");
  expect(handle().tabIndex).toBe(0);
  expect(handle().getAttribute("aria-valuenow")).toBe("540");
  expect(handle().getAttribute("aria-valuemin")).toBe("320");
  expect(handle().getAttribute("aria-valuemax")).toBe("800");
});

it("resizes from the keyboard within its bounds, keeps the width, and resets on Enter or double-click", () => {
  const view = mount();
  key(view.handle(), "ArrowLeft");
  expect(view.width()).toBe(556);
  key(view.handle(), "ArrowLeft", true);
  expect(view.width()).toBe(620);
  key(view.handle(), "ArrowRight");
  expect(view.width()).toBe(604);
  expect(localStorage.getItem(KEY)).toBe("604");
  key(view.handle(), "End");
  expect(view.width()).toBe(800);
  key(view.handle(), "ArrowLeft");
  expect(view.width()).toBe(800);
  key(view.handle(), "Home");
  expect(view.width()).toBe(320);
  key(view.handle(), "Enter");
  expect(view.width()).toBe(540);
  key(view.handle(), "End");
  act(() => { view.handle().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
  expect(view.width()).toBe(540);
  expect(localStorage.getItem(KEY)).toBe("540");
  // Another device setting survives a remount.
  key(view.handle(), "ArrowLeft");
  cleanup?.();
  expect(mount().width()).toBe(556);
});
