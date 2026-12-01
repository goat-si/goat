// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SharedTitlebarControls, TopBar } from "./TopBar.tsx";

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

describe("TopBar / SharedTitlebarControls bell -> Inbox wiring", () => {
  it("renders a live, clickable bell in TopBar with needs-you count and invokes onOpenInbox", () => {
    const onOpenInbox = vi.fn();
    const view = mount(
      <TopBar
        lights={<div />}
        sidebarOpen={true}
        expandedWithSidebar={true}
        showBell={true}
        bellCount={3}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onOpenInbox={onOpenInbox}
        title={<span>Workspace</span>}
      />,
    );

    const bellContainer = view.container.querySelector("[data-thread-sidebar-bell]");
    expect(bellContainer).not.toBeNull();
    const bellButton = bellContainer?.querySelector("button");
    expect(bellButton).not.toBeNull();
    expect(bellButton?.disabled).toBe(false);
    expect(bellButton?.getAttribute("aria-disabled")).toBeNull();
    expect(bellButton?.getAttribute("data-planned")).toBeNull();
    expect(bellButton?.getAttribute("title")).toBeNull();
    expect(bellButton?.getAttribute("aria-label")).toBe("Open Inbox");
    expect(bellButton?.getAttribute("aria-describedby")).toBe("thread-sidebar-bell-count");
    expect(bellContainer?.textContent).toContain("3");

    act(() => {
      bellButton?.click();
    });
    expect(onOpenInbox).toHaveBeenCalledTimes(1);

    view.unmount();
  });

  it("sets aria-current='page' when inboxActive is true and keeps plain 'Open Inbox' label when count is 0", () => {
    const onOpenInbox = vi.fn();
    const view = mount(
      <SharedTitlebarControls
        sidebarOpen={true}
        wordmark={true}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onOpenInbox={onOpenInbox}
        inboxActive={true}
        bellCount={0}
      />,
    );

    const bellButton = view.container.querySelector("[data-thread-sidebar-bell] button");
    expect(bellButton).not.toBeNull();
    expect(bellButton?.getAttribute("aria-label")).toBe("Open Inbox");
    expect(bellButton?.getAttribute("aria-current")).toBe("page");
    expect(bellButton?.getAttribute("data-planned")).toBeNull();

    act(() => {
      bellButton?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(onOpenInbox).toHaveBeenCalledTimes(1);

    view.unmount();
  });
});
