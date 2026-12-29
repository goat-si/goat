// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { RailThreadsButton } from "./RailThreadsButton.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it.each([true, false])("uses native button activation and focus when active is %s", (active) => {
  const onClick = vi.fn();
  const onKeyDown = vi.fn();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  try {
    act(() => root.render(
      <RailThreadsButton
        active={active}
        button={{ role: "button", tabIndex: 0, "aria-label": "Threads", onClick, onKeyDown }}
      />,
    ));
    const button = host.querySelector<HTMLButtonElement>("button[data-rail-threads]");
    if (!button) throw new Error("Missing native Threads button");
    expect(button.type).toBe("button");
    expect(button.hasAttribute("role")).toBe(false);
    expect(button.hasAttribute("tabindex")).toBe(false);
    expect(button.getAttribute("aria-label")).toBe("Threads");
    expect(button.getAttribute("aria-current")).toBe(active ? "page" : null);
    button.focus();
    expect(document.activeElement).toBe(button);
    act(() => {
      button.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      button.click();
    });
    expect(onKeyDown).not.toHaveBeenCalled();
    expect(onClick).toHaveBeenCalledTimes(1);
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});
