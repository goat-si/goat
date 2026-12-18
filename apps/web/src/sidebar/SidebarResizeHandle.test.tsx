// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as P from "../paper/parts.tsx";
import { SidebarResizeHandle } from "./SidebarResizeHandle.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
});

describe("SidebarResizeHandle curved 14px docked-well highlight & ref stability", () => {
  it("drives curved [data-main-well] hover/focus/drag highlight in P.Frame (Settings/Bots) and cleans up on unmount", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const renderWithSidebar = (showHandle: boolean) => {
      act(() => {
        root.render(
          createElement(P.Frame, {
            top: createElement("div"),
            rail: createElement("div"),
            sidebar: createElement(
              "div",
              { "data-resizable-sidebar": "" },
              createElement(P.Sidebar, { children: createElement("div") }),
              showHandle
                ? createElement(SidebarResizeHandle, {
                    width: 236,
                    minWidth: 168,
                    maxWidth: 480,
                    onCommitWidth: () => {},
                    onReset: () => {},
                  })
                : null,
            ),
            main: createElement("div", { "data-test-settings-main": "" }),
          }),
        );
      });
    };

    renderWithSidebar(true);
    const well = container.querySelector<HTMLDivElement>("[data-main-well]")!;
    const handle = container.querySelector<HTMLDivElement>("[data-sidebar-resize-handle]")!;
    expect(handle.querySelector("[data-resize-rail]")).toBeNull();

    act(() => {
      handle.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    expect(well.getAttribute("data-edge-hover")).toBe("true");
    act(() => {
      handle.dispatchEvent(new MouseEvent("mouseout", { bubbles: true }));
    });
    expect(well.getAttribute("data-edge-hover")).toBeNull();

    // Unmounting the handle while hovered clears all edge attributes on the docked well.
    act(() => {
      handle.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    expect(well.getAttribute("data-edge-hover")).toBe("true");
    renderWithSidebar(false);
    expect(well.getAttribute("data-edge-hover")).toBeNull();
    expect(well.getAttribute("data-edge-focus")).toBeNull();
    expect(well.getAttribute("data-edge-dragging")).toBeNull();

    const appCss = fs.readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    expect(appCss).toContain('[data-main-well=""]::before');
    expect(appCss).toContain('[data-main-well=""][data-edge-hover="true"]::before');
    expect(appCss).toContain('[data-main-well=""][data-edge-dragging="true"]::before');
    expect(appCss).toContain('[data-main-well=""][data-edge-focus="true"]::before');
    expect(appCss).toContain('[data-thread-frame][data-chat-away="true"] [data-sidebar-resize-handle=""]');
    const reducedMotionBlock = appCss.match(
      /@media \(prefers-reduced-motion: reduce\)\s*\{([^}]*\[data-main-well=""\]\[data-edge-hover="true"\]::before[^}]*transition:\s*none;[^}]*)\}/,
    );
    expect(reducedMotionBlock).not.toBeNull();
  });

  it("keeps ref identity stable across re-renders during keyboard resize and active pointer drags", () => {
    const committed: number[] = [];
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const renderFrame = (width: number, tick = 0) => {
      act(() => {
        root.render(
          createElement(P.Frame, {
            top: createElement("div", { "data-tick": tick }),
            rail: createElement("div"),
            sidebar: createElement(
              "div",
              { "data-resizable-sidebar": "" },
              createElement(P.Sidebar, { children: createElement("div") }),
              createElement(SidebarResizeHandle, {
                width,
                minWidth: 168,
                maxWidth: 480,
                onCommitWidth: (next) => {
                  committed.push(next);
                  renderFrame(next, tick + 1);
                },
                onReset: () => renderFrame(236, tick + 1),
              }),
            ),
            main: createElement("div"),
          }),
        );
      });
    };

    renderFrame(260);
    const well = container.querySelector<HTMLDivElement>("[data-main-well]")!;
    const handle = container.querySelector<HTMLDivElement>("[data-sidebar-resize-handle]")!;

    // Keyboard focus + ArrowLeft re-renders the handle with a new width; focus highlight must stay intact.
    const origMatches = handle.matches.bind(handle);
    const matchesSpy = vi.spyOn(handle, "matches").mockImplementation((selector) =>
      selector === ":focus-visible" ? true : origMatches(selector),
    );
    try {
      act(() => {
        handle.focus();
      });
      expect(well.getAttribute("data-edge-focus")).toBe("true");
      expect(well.getAttribute("data-edge-hover")).toBe("true");
      act(() => {
        handle.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
      });
      expect(committed).toEqual([244]);
      expect(well.getAttribute("data-edge-focus")).toBe("true");
      expect(well.getAttribute("data-edge-hover")).toBe("true");
      act(() => {
        handle.blur();
      });
      expect(well.getAttribute("data-edge-focus")).toBeNull();
      expect(well.getAttribute("data-edge-hover")).toBeNull();
    } finally {
      matchesSpy.mockRestore();
    }

    // Mid-drag re-render must NOT cancel the active pointer drag or snap width back.
    handle.setPointerCapture = vi.fn();
    handle.releasePointerCapture = vi.fn();
    handle.hasPointerCapture = vi.fn(() => true);
    const rafSpy = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      cb(0);
      return 1;
    });
    try {
      act(() => {
        handle.dispatchEvent(
          new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerId: 1, clientX: 244 }),
        );
      });
      expect(handle.getAttribute("data-dragging")).toBe("true");
      expect(well.getAttribute("data-edge-dragging")).toBe("true");

      // Parent re-renders mid-drag (e.g. host update).
      renderFrame(244, 99);
      expect(handle.getAttribute("data-dragging")).toBe("true");
      expect(well.getAttribute("data-edge-dragging")).toBe("true");

      act(() => {
        handle.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 1, clientX: 284 }));
        handle.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, pointerId: 1, clientX: 284 }));
      });
      expect(committed).toEqual([244, 284]);
      expect(handle.getAttribute("data-dragging")).toBeNull();
      expect(well.getAttribute("data-edge-dragging")).toBeNull();
    } finally {
      rafSpy.mockRestore();
    }
  });
});
