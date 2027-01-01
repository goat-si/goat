// @vitest-environment jsdom
import type { MouseEvent as ReactMouseEvent } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { handleDiffPanelHeaderClick, isDiffHeaderSelectionClick } from "./diffHeaderSelection.ts";

afterEach(() => {
  window.getSelection()?.removeAllRanges();
  document.body.innerHTML = "";
});

function makeReactClick(
  currentTarget: HTMLElement,
  detail = 1,
  composedPath: EventTarget[] = [currentTarget],
): ReactMouseEvent<HTMLElement> {
  return { detail, currentTarget, nativeEvent: { composedPath: () => composedPath } } as unknown as ReactMouseEvent<HTMLElement>;
}

describe("isDiffHeaderSelectionClick", () => {
  it("blocks header click during light DOM selection and allows normal clicks or keyboard activation", () => {
    const wrapper = document.createElement("div");
    const header = document.createElement("div");
    header.setAttribute("data-diffs-header", "");
    const title = document.createElement("span");
    title.setAttribute("data-title", "");
    const text = document.createTextNode("src/components/DiffPanel.tsx");
    title.appendChild(text);
    header.appendChild(title);
    wrapper.appendChild(header);
    document.body.appendChild(wrapper);

    expect(isDiffHeaderSelectionClick(makeReactClick(wrapper), [title, header, wrapper])).toBe(false);

    const range = document.createRange();
    range.setStart(text, 0);
    range.setEnd(text, 14);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    expect(isDiffHeaderSelectionClick(makeReactClick(wrapper), [title, header, wrapper])).toBe(true);
    expect(isDiffHeaderSelectionClick(makeReactClick(wrapper, 0), [title, header, wrapper])).toBe(false);

    const onOpenFile = vi.fn();
    handleDiffPanelHeaderClick(makeReactClick(wrapper, 1, [title, header, wrapper]), {
      onOpenFile,
      onToggleHeaderPath: vi.fn(),
    });
    expect(onOpenFile).not.toHaveBeenCalled();
  });

  it("blocks header click when selection lives inside a Pierre Shadow DOM root", () => {
    const wrapper = document.createElement("div");
    const host = document.createElement("diffs-container");
    const shadow = host.shadowRoot ?? host.attachShadow({ mode: "open" });
    const header = document.createElement("div");
    header.setAttribute("data-diffs-header", "");
    shadow.appendChild(header);
    wrapper.appendChild(host);
    document.body.appendChild(wrapper);

    Object.defineProperty(shadow, "getSelection", { configurable: true, value: () => ({ isCollapsed: false, rangeCount: 1 }) });
    expect(isDiffHeaderSelectionClick(makeReactClick(wrapper), [header, shadow, host, wrapper])).toBe(true);
  });
});
