// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadFind } from "./timeline/ThreadFind.tsx";
import {
  closeThreadFind,
  openThreadFind,
  useThreadFindStore,
} from "../../components/chat/threadFindStore.ts";
import { ExpandedImageDialog } from "../components/chat/ExpandedImageDialog.tsx";
import type { ExpandedImagePreview } from "../components/chat/ExpandedImagePreview.tsx";
import { surfaceShortcutActionForKey } from "../components/RightPanelTabs.tsx";
import { registerCommands } from "../shortcuts/dispatcher.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function keyDownEvent(
  key: string,
  options: { isComposing?: boolean; keyCode?: number; bubbles?: boolean; cancelable?: boolean } = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    isComposing: options.isComposing ?? false,
    bubbles: options.bubbles ?? true,
    cancelable: options.cancelable ?? true,
  });
  if (options.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
  }
  return event;
}

beforeEach(() => {
  document.body.innerHTML = "";
  closeThreadFind();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  closeThreadFind();
  vi.restoreAllMocks();
});

describe("W7-3b IME guards in v1/seam handlers", () => {
  it("ThreadFind ignores Escape when isComposing is true or keyCode is 229", () => {
    openThreadFind("thread-ime-1");
    render(
      createElement(
        ThreadFind,
        {
          enabled: true,
          threadKey: "thread-ime-1",
          items: [],
          hasOlder: false,
          loading: false,
          pageError: null,
          onLoadOlder: vi.fn(),
          connected: true,
        },
        createElement("div", null, "timeline"),
      ),
    );
    expect(useThreadFindStore.getState().threadKey).toBe("thread-ime-1");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(useThreadFindStore.getState().threadKey).toBe("thread-ime-1");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(useThreadFindStore.getState().threadKey).toBeNull();
  });

  it("ExpandedImageDialog ignores Escape and Arrow navigation during IME composition", () => {
    const onClose = vi.fn();
    const preview: ExpandedImagePreview = {
      images: [
        { src: "https://example.com/1.png", name: "one.png" },
        { src: "https://example.com/2.png", name: "two.png" },
      ],
      index: 0,
    };
    render(createElement(ExpandedImageDialog, { preview, onClose }));
    expect(document.body.textContent).toContain("one.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: true, keyCode: 39 }));
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: false, keyCode: 229 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("one.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("ArrowRight", { isComposing: false, keyCode: 39 }));
    });
    expect(document.body.textContent).toContain("two.png");

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("RightPanelTabs surfaceShortcutActionForKey ignores isComposing and keyCode 229", () => {
    const actions = [{ id: "terminal", available: true, shortcut: "t" }] as const;
    const base = {
      altKey: false,
      ctrlKey: false,
      metaKey: false,
      defaultPrevented: false,
      key: "t",
    };

    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: true, keyCode: 84 })).toBeNull();
    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: false, keyCode: 229 })).toBeNull();
    expect(surfaceShortcutActionForKey(actions, { ...base, isComposing: false, keyCode: 84 })?.id).toBe(
      "terminal",
    );
  });

  it("registerCommands observer ignores IME composing and keyCode 229 events", () => {
    const observe = vi.fn();
    const unregister = registerCommands({}, { observe });
    try {
      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: true, keyCode: 34 }));
      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: false, keyCode: 229 }));
      expect(observe).not.toHaveBeenCalled();

      window.dispatchEvent(keyDownEvent("PageDown", { isComposing: false, keyCode: 34 }));
      expect(observe).toHaveBeenCalledTimes(1);
    } finally {
      unregister();
    }
  });
});
