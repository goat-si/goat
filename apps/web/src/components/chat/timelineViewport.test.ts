// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { attachTimelineViewport, resolveTimelineEndMaintenance } from "./timelineViewport.ts";

afterEach(() => {
  window.getSelection()?.removeAllRanges();
  document.body.innerHTML = "";
});

function createScrollableNode(): { node: HTMLDivElement; textNode: Text } {
  const node = document.createElement("div");
  const paragraph = document.createElement("p");
  const textNode = document.createTextNode("Streaming assistant message text to copy");
  paragraph.appendChild(textNode);
  node.appendChild(paragraph);
  document.body.appendChild(node);
  Object.defineProperty(node, "scrollHeight", { configurable: true, get: () => 2000 });
  Object.defineProperty(node, "clientHeight", { configurable: true, get: () => 500 });
  Object.defineProperty(node, "scrollTop", { configurable: true, get: () => 1500, set: () => {} });
  Object.defineProperty(node, "offsetWidth", { configurable: true, get: () => 800 });
  Object.defineProperty(node, "clientWidth", { configurable: true, get: () => 784 });
  node.getBoundingClientRect = () => ({ left: 0, right: 800, top: 0, bottom: 500, width: 800, height: 500, x: 0, y: 0, toJSON: () => ({}) });
  return { node, textNode };
}

describe("TimelineViewport selection pause", () => {
  it("tracks pointer drag >= 3px and non-collapsed text selections inside the timeline without pausing on bare clicks", () => {
    const { node, textNode } = createScrollableNode();
    const viewport = attachTimelineViewport(node);
    const changes: boolean[] = [];
    const unsubscribe = viewport.onSelectionActiveChange?.((active) => changes.push(active));

    expect(viewport.isSelectionActive?.()).toBe(false);

    node.dispatchEvent(new MouseEvent("pointerdown", { button: 0, buttons: 1, clientX: 120, clientY: 200, bubbles: true }));
    window.dispatchEvent(new MouseEvent("pointerup", { button: 0, buttons: 0, clientX: 120, clientY: 200 }));
    expect(viewport.isSelectionActive?.()).toBe(false);
    expect(changes).toEqual([]);

    node.dispatchEvent(new MouseEvent("pointerdown", { button: 0, buttons: 1, clientX: 120, clientY: 200, bubbles: true }));
    window.dispatchEvent(new MouseEvent("pointermove", { button: 0, buttons: 1, clientX: 140, clientY: 200 }));
    expect(viewport.isSelectionActive?.()).toBe(true);
    expect(changes).toEqual([true]);

    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 18);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
    window.dispatchEvent(new MouseEvent("pointerup", { button: 0, buttons: 0, clientX: 140, clientY: 200 }));
    expect(viewport.isSelectionActive?.()).toBe(true);

    selection.removeAllRanges();
    document.dispatchEvent(new Event("selectionchange"));
    expect(viewport.isSelectionActive?.()).toBe(false);
    expect(changes).toEqual([true, false]);

    const onChange = vi.fn();
    viewport.onSelectionActiveChange?.(onChange);
    unsubscribe?.();
    viewport.dispose();
    expect(onChange).not.toHaveBeenCalled();

    expect(
      resolveTimelineEndMaintenance({
        citationPositioning: false, restoringThreadPosition: false, rememberedAtEnd: true, anchoredEndSpace: false,
        liveFollowEnabled: true, selectionActive: true, fullscreenAppRowId: null, disclosureToggleSettling: false,
        isWorking: true, syncing: false, prefersReducedMotion: false, settlingListIdentity: null, smooth: "smooth", instant: "instant",
      }),
    ).toBe(false);
  });
});
