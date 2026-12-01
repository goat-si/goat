// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RailThreadsButton } from "./RailThreadsButton.tsx";

afterEach(() => {
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mount(node: React.ReactElement) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  return {
    container,
    unmount: () => {
      act(() => {
        root.unmount();
      });
      container.remove();
    },
  };
}

describe("RailThreadsButton", () => {
  it("renders a semantic <button type='button'> without role='button', sets aria-current='page' and active fill when active", () => {
    const onClick = vi.fn();
    const manualKeyDown = vi.fn();
    const view = mount(
      <RailThreadsButton
        active={true}
        button={{
          role: "button",
          tabIndex: 0,
          "aria-label": "Threads",
          onClick,
          onKeyDown: manualKeyDown,
        }}
      />,
    );

    const btn = view.container.querySelector<HTMLButtonElement>("[data-rail-threads]");
    expect(btn).not.toBeNull();
    expect(btn?.tagName).toBe("BUTTON");
    expect(btn?.getAttribute("type")).toBe("button");
    expect(btn?.getAttribute("role")).toBeNull();
    expect(btn?.getAttribute("tabindex")).toBeNull();
    expect(btn?.getAttribute("aria-label")).toBe("Threads");
    expect(btn?.getAttribute("aria-current")).toBe("page");
    expect(btn?.getAttribute("data-active")).toBe("true");
    expect(btn?.style.backgroundColor).toBe("var(--goat2-row-selected, var(--goat2-surface-muted, #F3F3F3))");
    expect(btn?.querySelector("svg")?.getAttribute("data-icon")).toBe("threads-align-left");
    expect(btn?.querySelector("path")?.getAttribute("stroke")).toBe("var(--goat2-ink, #0D0D0D)");

    act(() => {
      btn?.click();
    });
    expect(onClick).toHaveBeenCalledTimes(1);

    // Stripped manual keydown handler does not double-fire on synthetic keydown.
    act(() => {
      btn?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(manualKeyDown).not.toHaveBeenCalled();

    view.unmount();
  });

  it("uses transparent background, muted icon stroke, and omits aria-current when inactive", () => {
    const onClick = vi.fn();
    const view = mount(
      <RailThreadsButton
        active={false}
        button={{
          "aria-label": "Threads",
          onClick,
        }}
      />,
    );

    const btn = view.container.querySelector<HTMLButtonElement>("[data-rail-threads]");
    expect(btn?.tagName).toBe("BUTTON");
    expect(btn?.getAttribute("type")).toBe("button");
    expect(btn?.getAttribute("role")).toBeNull();
    expect(btn?.getAttribute("aria-current")).toBeNull();
    expect(btn?.getAttribute("data-active")).toBe("false");
    expect(btn?.style.backgroundColor).toBe("transparent");
    expect(btn?.querySelector("path")?.getAttribute("stroke")).toBe("var(--goat2-muted, #5D5D5D)");

    // Focusable native button activates cleanly on click.
    btn?.focus();
    expect(document.activeElement).toBe(btn);
    act(() => {
      btn?.click();
    });
    expect(onClick).toHaveBeenCalledTimes(1);

    view.unmount();
  });
});
