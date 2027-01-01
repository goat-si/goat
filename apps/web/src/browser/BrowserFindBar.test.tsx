// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers IME composition, modifier chords, overlay layering, and Escape leak matrix
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BrowserFindBar } from "./BrowserFindBar.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

function renderFindBar(onClose: () => void) {
  act(() => {
    root.render(
      <BrowserFindBar runtimeTabId="tab-1" open={true} focusNonce={1} onClose={onClose} />,
    );
  });
}

describe("BrowserFindBar IME Escape guard (PR-023)", () => {
  it("does not close the find bar when Escape is part of an active IME composition (isComposing or keyCode 229)", () => {
    const onClose = vi.fn();
    renderFindBar(onClose);
    const input = container.querySelector<HTMLInputElement>("input[data-browser-find-input]");
    expect(input).not.toBeNull();

    act(() => {
      input!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true }),
      );
    });
    expect(onClose).not.toHaveBeenCalled();

    // WebKit/macOS Korean IME emits isComposing=false with keyCode=229 on composition cancel.
    const webkitEscape = new KeyboardEvent("keydown", {
      key: "Escape",
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(webkitEscape, "keyCode", { value: 229 });
    act(() => {
      input!.dispatchEvent(webkitEscape);
    });
    expect(onClose).not.toHaveBeenCalled();

    // Plain Escape (not composing) closes the find bar.
    act(() => {
      input!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", isComposing: false, bubbles: true, cancelable: true }),
      );
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("guards Process IME Escape/Enter and stops plain Escape from leaking to parent window/split handlers (#9b)", () => {
    const onClose = vi.fn();
    const parentWindowEscape = vi.fn();
    const parentBubbleEscape = vi.fn();
    window.addEventListener("keydown", parentBubbleEscape);
    container.addEventListener("keydown", parentWindowEscape);
    try {
      renderFindBar(onClose);
      const input = container.querySelector<HTMLInputElement>("input[data-browser-find-input]")!;

      // IME key === "Process" (code: "Escape" or "Enter") must not close or step.
      act(() => {
        input.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Process", code: "Escape", bubbles: true, cancelable: true }),
        );
      });
      expect(onClose).not.toHaveBeenCalled();

      // Plain Escape closes find bar and stops propagation so neither parent nor window bubble sees it.
      parentWindowEscape.mockClear();
      parentBubbleEscape.mockClear();
      const esc = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
      act(() => {
        input.dispatchEvent(esc);
      });
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(esc.defaultPrevented).toBe(true);
      expect(parentWindowEscape).not.toHaveBeenCalled();
      expect(parentBubbleEscape).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", parentBubbleEscape);
      container.removeEventListener("keydown", parentWindowEscape);
    }
  });

  it("yields Escape when a higher-tier overlay owns it and ignores modified Escape chords (R1 P1)", () => {
    const onClose = vi.fn();
    renderFindBar(onClose);
    const input = container.querySelector<HTMLInputElement>("input[data-browser-find-input]")!;

    // Modified Escape chords (Shift+Escape, Cmd+Shift+Escape) must not close the find bar.
    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", shiftKey: true, bubbles: true, cancelable: true }));
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(onClose).not.toHaveBeenCalled();

    // Higher-tier dialog open above: BrowserFindBar must yield Escape (both capture layer and React onKeyDown).
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.appendChild(dialog);
    try {
      const esc = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
      act(() => {
        input.dispatchEvent(esc);
      });
      expect(onClose).not.toHaveBeenCalled();
      expect(esc.defaultPrevented).toBe(false);
    } finally {
      dialog.remove();
    }
  });
});
