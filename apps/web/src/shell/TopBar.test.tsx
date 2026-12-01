// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RailThreadsButton } from "./RailThreadsButton.tsx";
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

describe("TopBar / SharedTitlebarControls bell -> Activity/Projects view toggle", () => {
  it("renders a live pressed Bell in Activity view with needs-you count and invokes onToggleActivity", () => {
    const onToggleActivity = vi.fn();
    const view = mount(
      <TopBar
        lights={<div />}
        sidebarOpen={true}
        expandedWithSidebar={true}
        showBell={true}
        bellCount={3}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onToggleActivity={onToggleActivity}
        activityActive={true}
        activityShortcutLabel="⌥⌘U"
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
    expect(bellButton?.getAttribute("aria-current")).toBeNull();
    expect(bellButton?.getAttribute("aria-label")).toBe("Turn off activity view, 3 in Priority");
    expect(bellButton?.getAttribute("aria-pressed")).toBe("true");
    expect(bellButton?.hasAttribute("data-pressed")).toBe(true);
    expect(bellButton?.getAttribute("aria-describedby")).toBe("thread-sidebar-bell-count");
    expect(bellContainer?.textContent).toContain("3");

    act(() => {
      bellButton?.click();
    });
    expect(onToggleActivity).toHaveBeenCalledTimes(1);

    view.unmount();
  });

  it("renders unpressed Bell in Projects view with GOAT 1 'View activity' labels", () => {
    const onToggleActivity = vi.fn();
    const view = mount(
      <SharedTitlebarControls
        sidebarOpen={true}
        wordmark={true}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onToggleActivity={onToggleActivity}
        activityActive={false}
        bellCount={0}
      />,
    );

    const bellButton = view.container.querySelector("[data-thread-sidebar-bell] button");
    expect(bellButton).not.toBeNull();
    expect(bellButton?.getAttribute("aria-label")).toBe("View activity");
    expect(bellButton?.getAttribute("aria-pressed")).toBe("false");
    expect(bellButton?.hasAttribute("data-pressed")).toBe(false);
    expect(bellButton?.getAttribute("aria-current")).toBeNull();
    expect(bellButton?.getAttribute("data-planned")).toBeNull();

    act(() => {
      bellButton?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(onToggleActivity).toHaveBeenCalledTimes(1);

    view.unmount();
  });

  it("includes Priority count in 'View activity' label when Projects view is active and bellCount > 0", () => {
    const view = mount(
      <SharedTitlebarControls
        sidebarOpen={true}
        wordmark={true}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onToggleActivity={vi.fn()}
        activityActive={false}
        bellCount={2}
      />,
    );

    const bellButton = view.container.querySelector("[data-thread-sidebar-bell] button");
    expect(bellButton?.getAttribute("aria-label")).toBe("View activity, 2 in Priority");
    expect(bellButton?.getAttribute("aria-pressed")).toBe("false");
    expect(bellButton?.hasAttribute("data-pressed")).toBe(false);
    expect(view.container.querySelector("#thread-sidebar-bell-count")?.textContent).toBe("2");

    view.unmount();
  });

  it("omits the Bell toggle completely when showBell is false (non-Threads modes)", () => {
    const view = mount(
      <TopBar
        lights={<div />}
        sidebarOpen={true}
        expandedWithSidebar={true}
        showBell={false}
        bellCount={4}
        onToggleSidebar={vi.fn()}
        onOpenGoat={vi.fn()}
        onToggleActivity={vi.fn()}
        activityActive={true}
        title={<span>Settings</span>}
      />,
    );

    expect(view.container.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    view.unmount();
  });
});

describe("RailThreadsButton -> Mobile text.alignleft / IconAlignLeft glyph", () => {
  it("renders the Mobile Threads icon instead of the House/Home glyph and handles clicks", () => {
    const onOpenThreads = vi.fn();
    const view = mount(
      <RailThreadsButton
        active={true}
        button={{
          role: "button",
          tabIndex: 0,
          "aria-label": "Threads",
          "data-active": true,
          onClick: onOpenThreads,
        }}
      />,
    );

    const root = view.container.querySelector<HTMLElement>("[data-rail-threads]");
    expect(root).not.toBeNull();
    expect(root?.getAttribute("aria-label")).toBe("Threads");

    const svg = root?.querySelector("svg");
    expect(svg).not.toBeNull();
    expect(svg?.getAttribute("data-icon")).toBe("threads-align-left");
    expect(svg?.getAttribute("width")).toBe("17");
    expect(svg?.getAttribute("height")).toBe("17");

    const paths = [...(svg?.querySelectorAll("path") ?? [])].map((path) => path.getAttribute("d"));
    expect(paths).toEqual(["M4 6h16", "M4 12h10", "M4 18h14"]);
    expect(paths.join(" ")).not.toContain("M15 21v-8");
    expect(svg?.querySelector("path")?.getAttribute("stroke")).toBe("var(--goat2-ink, #0D0D0D)");

    act(() => {
      root?.click();
    });
    expect(onOpenThreads).toHaveBeenCalledTimes(1);
    view.unmount();

    const inactiveView = mount(
      <RailThreadsButton
        active={false}
        button={{
          role: "button",
          tabIndex: 0,
          "aria-label": "Threads",
          "data-active": false,
          onClick: onOpenThreads,
        }}
      />,
    );
    expect(inactiveView.container.querySelector("[data-rail-threads] path")?.getAttribute("stroke")).toBe(
      "var(--goat2-muted, #5D5D5D)",
    );
    inactiveView.unmount();
  });
});
