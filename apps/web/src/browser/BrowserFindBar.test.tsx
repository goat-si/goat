// @vitest-environment jsdom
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
});
