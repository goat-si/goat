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

describe("TopBar / SharedTitlebarControls lineless logo-only chrome (no topbar bell)", () => {
  it.each(["win32", "linux", "darwin"])("keeps actions outside native controls on %s as the caption changes", (platform) => {
    const overlay = new EventTarget();
    let left = 0;
    Object.assign(overlay, {
      visible: true,
      getTitlebarAreaRect: () => ({ x: left, right: innerWidth - 138, width: innerWidth - 138 - left }),
    });
    vi.stubGlobal("goat2Desktop", { platform });
    Object.defineProperty(navigator, "windowControlsOverlay", { configurable: true, value: overlay });
    const view = mount(<TopBar lights={null} sidebarOpen expandedWithSidebar onToggleSidebar={() => {}} onOpenGoat={() => {}} title="GOAT" />);
    try {
      const buttons = view.container.querySelector<HTMLElement>("[data-topleft]")!;
      const bar = view.container.querySelector<HTMLElement>("[data-topbar]")!;
      expect(buttons.style.paddingLeft).toBe("16px");
      expect(bar.style.paddingRight).toBe("138px");
      left = 96;
      act(() => { overlay.dispatchEvent(new Event("geometrychange")); });
      expect(buttons.style.paddingLeft).toBe("112px");
      Object.assign(overlay, { visible: false });
      act(() => { overlay.dispatchEvent(new Event("geometrychange")); });
      expect(bar.style.paddingRight).toBe("0px");
    } finally {
      view.unmount();
      Reflect.deleteProperty(navigator, "windowControlsOverlay");
      vi.unstubAllGlobals();
    }
  });
  it("renders ONLY the GOAT logo SVG right-aligned flush to the sidebar edge and omits the legacy bell", () => {
    const onOpenGoat = vi.fn();
    const view = mount(
      <TopBar
        lights={<div />}
        sidebarOpen={true}
        expandedWithSidebar={true}
        showBell={true}
        bellCount={3}
        onToggleSidebar={vi.fn()}
        onOpenGoat={onOpenGoat}
        onToggleActivity={vi.fn()}
        activityActive={true}
        activityShortcutLabel="⌥⌘U"
        title={<span>Workspace</span>}
      />,
    );

    expect(view.container.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    const brandLink = view.container.querySelector<HTMLAnchorElement>("[data-goat-brand]");
    expect(brandLink).not.toBeNull();
    expect(brandLink?.className).toContain("ml-auto");
    expect(brandLink?.querySelector("svg")).not.toBeNull();
    expect(brandLink?.textContent?.trim()).toBe("");

    act(() => {
      brandLink?.click();
    });
    expect(onOpenGoat).toHaveBeenCalledTimes(1);

    view.unmount();
  });

  it("keeps sidebar toggle anchored left and never renders a topbar bell even when bellCount is passed", () => {
    const onToggleSidebar = vi.fn();
    const view = mount(
      <SharedTitlebarControls
        sidebarOpen={false}
        onToggleSidebar={onToggleSidebar}
        onOpenGoat={vi.fn()}
        bellCount={5}
      />,
    );

    expect(view.container.querySelector("[data-thread-sidebar-bell]")).toBeNull();
    const toggleBtn = view.container.querySelector<HTMLButtonElement>('[data-sidebar="trigger"]');
    expect(toggleBtn).not.toBeNull();
    expect(toggleBtn?.getAttribute("aria-pressed")).toBe("false");

    act(() => {
      toggleBtn?.click();
    });
    expect(onToggleSidebar).toHaveBeenCalledTimes(1);

    const brandLink = view.container.querySelector<HTMLAnchorElement>("[data-goat-brand]");
    expect(brandLink?.className).not.toContain("ml-auto");
    expect(brandLink?.textContent?.trim()).toBe("");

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
