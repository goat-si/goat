// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SplitDivider, type SplitDividerProps } from "./SplitDivider.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let frames: Map<number, FrameRequestCallback>;
const spies = { onPreview: vi.fn(), onCommit: vi.fn(), onEqualize: vi.fn(), onCancel: vi.fn() };

function render(over: Partial<SplitDividerProps> = {}) {
  act(() => root.render(<SplitDivider line="vertical" label="Resize" value={500} min={400} max={900} step={16} largeStep={64} {...spies} {...over} />));
  return host.querySelector<HTMLElement>('[role="separator"]')!;
}

function pointer(node: Element, type: string, clientX: number) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, clientX });
  Object.defineProperty(event, "pointerId", { value: 1 });
  act(() => { node.dispatchEvent(event); });
}

function key(node: EventTarget, name: string, extra: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...extra });
  act(() => { node.dispatchEvent(event); });
  return event;
}

function runFrames() {
  const due = [...frames.values()];
  frames.clear();
  act(() => { for (const frame of due) frame(0); });
}

beforeEach(() => {
  frames = new Map();
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => { frames.set(++id, frame); return id; });
  vi.stubGlobal("cancelAnimationFrame", (frame: number) => { frames.delete(frame); });
  for (const spy of Object.values(spies)) spy.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

describe("SplitDivider drag", () => {
  it("draws at most once per frame and saves once, when the pointer is released", () => {
    const divider = render();
    pointer(divider, "pointerdown", 100);
    for (const x of [110, 120, 130]) pointer(divider, "pointermove", x);
    expect(frames.size).toBe(1);
    expect(spies.onPreview).not.toHaveBeenCalled();
    runFrames();
    expect(spies.onPreview).toHaveBeenCalledExactlyOnceWith(530, divider);
    expect(spies.onCommit).not.toHaveBeenCalled();
    pointer(divider, "pointerup", 140);
    // The browser drops the capture right after the release: that must not save a second time.
    pointer(divider, "lostpointercapture", 140);
    expect(spies.onCommit).toHaveBeenCalledExactlyOnceWith(540);
  });

  it("Escape cancels the drag, restores the start value and keeps the key from everything else", () => {
    const divider = render();
    const outside = vi.fn();
    window.addEventListener("keydown", outside);
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointermove", 200);
    const event = key(document.body, "Escape");
    window.removeEventListener("keydown", outside);
    expect(event.defaultPrevented).toBe(true);
    expect(outside).not.toHaveBeenCalled();
    expect(spies.onCancel).toHaveBeenCalledOnce();
    expect(frames.size).toBe(0);
    pointer(divider, "pointerup", 200);
    expect(spies.onCommit).not.toHaveBeenCalled();
    expect(key(document.body, "Escape").defaultPrevented).toBe(false);
  });

  it("draws the start value again when the caller keeps no preview of its own", () => {
    const divider = render({ onCancel: undefined });
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointermove", 200);
    pointer(divider, "pointercancel", 200);
    expect(spies.onPreview).toHaveBeenLastCalledWith(500, divider);
    expect(spies.onCommit).not.toHaveBeenCalled();
  });

  it("keeps the last width when the capture is lost, and clamps to the range", () => {
    const divider = render({ direction: -1 });
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointermove", -2000);
    pointer(divider, "lostpointercapture", -2000);
    expect(spies.onCommit).toHaveBeenCalledExactlyOnceWith(900);
  });

  it("Escape returns to the value the split has now, when it changed during the drag", () => {
    const divider = render({ onCancel: undefined });
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointermove", 200);
    render({ onCancel: undefined, value: 650 });
    key(document.body, "Escape");
    expect(spies.onPreview).toHaveBeenLastCalledWith(650, divider);
  });

  it("a divider removed in the middle of a drag drops the preview", () => {
    const divider = render();
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointermove", 200);
    act(() => root.render(null));
    expect(spies.onCancel).toHaveBeenCalledOnce();
    expect(frames.size).toBe(0);
    expect(spies.onCommit).not.toHaveBeenCalled();
  });

  it("a click without movement saves nothing, and a divider removed in a drag lets go of Escape", () => {
    const divider = render();
    pointer(divider, "pointerdown", 100);
    pointer(divider, "pointerup", 100);
    expect(spies.onCommit).not.toHaveBeenCalled();
    pointer(divider, "pointerdown", 100);
    act(() => root.render(null));
    expect(key(document.body, "Escape").defaultPrevented).toBe(false);
  });
});

describe("SplitDivider keyboard", () => {
  it("steps with arrows, takes larger steps with Shift, and jumps with Home and End", () => {
    const divider = render();
    expect(divider.tabIndex).toBe(0);
    key(divider, "ArrowRight");
    key(divider, "ArrowLeft", { shiftKey: true });
    key(divider, "Home");
    key(divider, "End");
    expect(spies.onCommit.mock.calls).toEqual([[516], [436], [400], [900]]);
    expect(key(divider, "ArrowUp").defaultPrevented).toBe(false);
  });

  it("follows the line: a horizontal divider takes up and down, a panel docked right grows to the left", () => {
    key(render({ line: "horizontal" }), "ArrowDown");
    key(render({ direction: -1 }), "ArrowLeft");
    expect(spies.onCommit.mock.calls).toEqual([[516], [516]]);
  });

  it("evens the split on Enter and on a double-click, and leaves chords to the workspace", () => {
    const divider = render();
    key(divider, "Enter");
    act(() => { divider.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    expect(spies.onEqualize).toHaveBeenCalledTimes(2);
    expect(key(divider, "ArrowRight", { metaKey: true, altKey: true }).defaultPrevented).toBe(false);
    expect(spies.onCommit).not.toHaveBeenCalled();
  });
});
