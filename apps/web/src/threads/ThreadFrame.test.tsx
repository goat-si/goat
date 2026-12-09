// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ThreadFrame } from "./ThreadFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let unmount: (() => void) | null = null;

afterEach(() => {
  unmount?.();
  unmount = null;
});

describe("ThreadFrame window controls", () => {
  it("shows the terminal drawer and right panel hints with the app tooltip, never a native title", () => {
    const toggleTerminal = vi.fn();
    const togglePanel = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    unmount = () => {
      act(() => root.unmount());
      container.remove();
    };
    act(() => {
      root.render(
        <ThreadFrame rail={null} main={null} header={null} lights={null} sidebar={null} toggle={null} stamp={null} sidebarWidth={0}
          bottom={{ role: "button", tabIndex: 0, "aria-label": "Toggle terminal drawer", "data-terminal-drawer-toggle": "", onClick: toggleTerminal,
            onKeyDown: (e) => { if (e.key === "Enter") toggleTerminal(); } }}
          bottomHint="Toggle terminal drawer (⌘J)"
          panel={{ role: "button", tabIndex: 0, "aria-label": "Toggle right panel", "data-right-panel-toggle": "", onClick: togglePanel }}
          panelHint="Toggle right panel" />,
      );
    });

    const terminal = container.querySelector<HTMLElement>("[data-terminal-drawer-toggle]");
    const panel = container.querySelector<HTMLElement>("[data-right-panel-toggle]");
    expect(terminal?.hasAttribute("title")).toBe(false);
    expect(panel?.hasAttribute("title")).toBe(false);
    // The terminal hint carries the shortcut or the unavailable reason, so it stays announced as a description.
    expect(terminal?.getAttribute("aria-description")).toBe("Toggle terminal drawer (⌘J)");
    expect(terminal?.getAttribute("aria-label")).toBe("Toggle terminal drawer");
    expect(terminal?.getAttribute("tabindex")).toBe("0");
    expect(panel?.getAttribute("aria-label")).toBe("Toggle right panel");

    // The tooltip wrapper keeps the control itself focusable and its own handlers working.
    act(() => terminal?.focus());
    expect(document.activeElement).toBe(terminal);
    act(() => { terminal?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    act(() => { terminal?.click(); panel?.click(); });
    expect(toggleTerminal).toHaveBeenCalledTimes(2);
    expect(togglePanel).toHaveBeenCalledTimes(1);
  });
});
