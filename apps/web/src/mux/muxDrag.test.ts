// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { beginMuxDrag, setMuxDropHandler, useMuxDrag, type MuxDragPayload, type MuxDragState } from "./muxDrag";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const PAYLOAD: MuxDragPayload = {
  entity: { kind: "terminal", threadKey: "local::thr-1", terminalId: "term-1", machineId: "local", cwd: "/repo" },
  sourcePaneId: "pane-1",
  label: "Terminal 1",
};

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let latestDrag: MuxDragState | null = null;
let unsetDrop: (() => void) | null = null;

function DragObserver() {
  latestDrag = useMuxDrag();
  return null;
}

function mountObserver() {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => {
    root!.render(createElement(DragObserver));
  });
}

function startActiveDrag() {
  act(() => {
    beginMuxDrag(
      { clientX: 10, clientY: 10, button: 0, isPrimary: true, pointerType: "mouse" },
      PAYLOAD,
    );
    document.dispatchEvent(new MouseEvent("pointermove", { clientX: 30, clientY: 10, bubbles: true, cancelable: true }));
  });
  expect(latestDrag?.payload.label).toBe("Terminal 1");
}

afterEach(() => {
  // Ensure any leftover drag is cancelled cleanly between tests.
  document.dispatchEvent(new Event("pointercancel"));
  unsetDrop?.();
  unsetDrop = null;
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  latestDrag = null;
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
});

describe("muxDrag cleanup on blur, visibilitychange, and IME-safe Escape (PR-030)", () => {
  it("cancels an active pane drag on window blur without invoking dropHandler", () => {
    const onDrop = vi.fn();
    unsetDrop = setMuxDropHandler(onDrop);
    mountObserver();
    startActiveDrag();

    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(latestDrag).toBeNull();

    // Subsequent pointermove/pointerup must not revive or drop the cancelled drag.
    act(() => {
      document.dispatchEvent(new MouseEvent("pointermove", { clientX: 80, clientY: 10, bubbles: true }));
      document.dispatchEvent(new MouseEvent("pointerup", { clientX: 80, clientY: 10, bubbles: true }));
    });
    expect(latestDrag).toBeNull();
    expect(onDrop).not.toHaveBeenCalled();
  });

  it("cancels an active pane drag when document visibilityState transitions to hidden", () => {
    const onDrop = vi.fn();
    unsetDrop = setMuxDropHandler(onDrop);
    mountObserver();
    startActiveDrag();

    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(latestDrag).toBeNull();
    expect(onDrop).not.toHaveBeenCalled();
  });

  it("ignores IME Escape (isComposing / keyCode 229) and cancels on real Escape", () => {
    const onDrop = vi.fn();
    unsetDrop = setMuxDropHandler(onDrop);
    mountObserver();
    startActiveDrag();

    const imeComposingEsc = new KeyboardEvent("keydown", {
      key: "Escape",
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    const imeKeyCode229Esc = new KeyboardEvent("keydown", {
      key: "Escape",
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(imeKeyCode229Esc, "keyCode", { value: 229, configurable: true });

    act(() => {
      document.dispatchEvent(imeComposingEsc);
      document.dispatchEvent(imeKeyCode229Esc);
    });
    expect(latestDrag?.payload.label).toBe("Terminal 1");

    const realEsc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => {
      document.dispatchEvent(realEsc);
    });
    expect(latestDrag).toBeNull();
    expect(realEsc.defaultPrevented).toBe(true);
    expect(onDrop).not.toHaveBeenCalled();
  });

  it("cleans up prior drag listeners if beginMuxDrag is invoked again before the first ends", () => {
    const onDrop = vi.fn();
    unsetDrop = setMuxDropHandler(onDrop);
    mountObserver();
    startActiveDrag();

    const secondPayload: MuxDragPayload = {
      entity: { kind: "terminal", threadKey: "local::thr-2", terminalId: "term-2", machineId: "local", cwd: "/repo" },
      sourcePaneId: "pane-2",
      label: "Terminal 2",
    };
    act(() => {
      beginMuxDrag(
        { clientX: 50, clientY: 50, button: 0, isPrimary: true, pointerType: "mouse" },
        secondPayload,
      );
      document.dispatchEvent(new MouseEvent("pointermove", { clientX: 70, clientY: 50, bubbles: true, cancelable: true }));
      document.dispatchEvent(new MouseEvent("pointerup", { clientX: 70, clientY: 50, bubbles: true, cancelable: true }));
    });
    expect(onDrop).toHaveBeenCalledTimes(1);
    expect(onDrop.mock.calls[0]?.[0]?.payload.label).toBe("Terminal 2");
  });
});
