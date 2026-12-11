// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Menu, MenuItem, MenuPopup, MenuSearchInput, MenuTrigger } from "./menu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  document.body.innerHTML = "";
});

function makeImeKeyDown(key: string, opts: { isComposing?: boolean; keyCode?: number } = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    bubbles: true,
    cancelable: true,
    isComposing: opts.isComposing ?? false,
  });
  if (opts.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: opts.keyCode, configurable: true });
  }
  return event;
}

describe("MenuSearchInput IME composition guards (PR-029)", () => {
  it("keeps Escape, ArrowDown, and ArrowUp inside MenuSearchInput during CJK IME composition", () => {
    const onOpenChange = vi.fn();
    const onParentKeyDown = vi.fn();
    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <div onKeyDown={onParentKeyDown}>
          <Menu
            open={open}
            onOpenChange={(next) => {
              onOpenChange(next);
              setOpen(next);
            }}
          >
            <MenuTrigger>Open</MenuTrigger>
            <MenuPopup>
              <MenuSearchInput aria-label="Filter items" placeholder="Filter..." />
              <MenuItem>Alpha</MenuItem>
              <MenuItem>Beta</MenuItem>
            </MenuPopup>
          </Menu>
        </div>
      );
    }

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root!.render(<Harness />);
    });

    const input = document.querySelector<HTMLInputElement>('input[aria-label="Filter items"]');
    expect(input).not.toBeNull();
    act(() => {
      input!.focus();
    });

    // Active composition (isComposing=true) and WebKit IME keyCode=229 must stay inside MenuSearchInput.
    const menuPopup = document.querySelector<HTMLElement>('[data-slot="menu-popup"]');
    expect(menuPopup).not.toBeNull();
    const popupKeySpy = vi.fn();
    menuPopup!.addEventListener("keydown", popupKeySpy);

    for (const evt of [
      makeImeKeyDown("ArrowDown", { isComposing: true }),
      makeImeKeyDown("ArrowUp", { isComposing: true }),
      makeImeKeyDown("Escape", { isComposing: true }),
      makeImeKeyDown("ArrowDown", { isComposing: false, keyCode: 229 }),
      makeImeKeyDown("ArrowUp", { isComposing: false, keyCode: 229 }),
      makeImeKeyDown("Escape", { isComposing: false, keyCode: 229 }),
    ]) {
      act(() => {
        input!.dispatchEvent(evt);
      });
    }

    // Menu remains open, focus stays on the input, and parent/React handlers did not see Escape/Arrows.
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(document.querySelector('[data-slot="menu-popup"]')).not.toBeNull();
    expect(document.activeElement).toBe(input);
    expect(onParentKeyDown).not.toHaveBeenCalled();

    // Non-IME Escape closes the menu normally.
    act(() => {
      input!.dispatchEvent(makeImeKeyDown("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
