// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("PreviewSessionStackSurface portaled Details placement after resize", () => {
  it("remeasures when a portaled Details popover positioner translates after resize without mutating the card itself", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1530 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 900 });
    (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };

    const host = document.createElement("div");
    const portal = document.createElement("div");
    document.body.append(host, portal);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      portal.remove();
      host.remove();
    };

    await act(async () => {
      root.render(
        <div data-chat-column="">
          <header data-chat-header="">Thread</header>
          <PreviewSessionStackSurface anchorKey="portaled-resize">
            <aside style={{ width: 240, height: 100 }}>Card</aside>
          </PreviewSessionStackSurface>
        </div>,
      );
    });

    const header = host.querySelector<HTMLElement>("[data-chat-header]")!;
    header.getBoundingClientRect = () => new DOMRect(0, 0, 1500, 40);

    // Build realistic Base UI portaled structure: [data-slot="popover-positioner"] -> [data-thread-details-panel="popover"] -> [data-thread-details-card]
    const positioner = document.createElement("div");
    positioner.setAttribute("data-slot", "popover-positioner");
    positioner.style.transform = "translate3d(1248px, 40px, 0px)";
    const panel = document.createElement("div");
    panel.setAttribute("data-thread-details-panel", "popover");
    const detailsCard = document.createElement("div");
    detailsCard.setAttribute("data-thread-details-card", "");
    detailsCard.getBoundingClientRect = () => {
      const match = positioner.style.transform.match(/translate3d\([^,]+,\s*([0-9.]+)px/);
      const y = match ? Number(match[1]) : 40;
      return new DOMRect(1248, y, 240, 160);
    };
    panel.append(detailsCard);
    positioner.append(panel);

    await act(async () => {
      portal.append(positioner);
      await Promise.resolve();
    });

    const stack = () => host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!;
    expect(Number.parseFloat(stack().style.top)).toBeGreaterThanOrEqual(40 + 160 + 11);

    // Simulate Base UI repositioning the portaled Details popover after a resize by mutating ONLY positioner.style.transform.
    await act(async () => {
      positioner.style.transform = "translate3d(1248px, 140px, 0px)";
      await Promise.resolve();
    });

    expect(Number.parseFloat(stack().style.top)).toBeGreaterThanOrEqual(140 + 160 + 11);
  });

  it("auto-hides on narrow viewports where the card gutter does not fit and restores when widened (DF-506)", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 900 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 800 });
    (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      usePreviewSessionStack.setState({ narrow: false });
    };

    let paneWidth = 900;
    await act(async () => {
      root.render(
        <div data-chat-column="">
          <header data-chat-header="">Thread</header>
          <PreviewSessionStackSurface anchorKey="narrow-test">
            <aside style={{ width: 240, height: 100 }}>Card</aside>
          </PreviewSessionStackSurface>
        </div>,
      );
    });

    const header = host.querySelector<HTMLElement>("[data-chat-header]")!;
    header.getBoundingClientRect = () => new DOMRect(0, 0, paneWidth, 40);

    await act(async () => {
      window.dispatchEvent(new Event("resize"));
    });

    const stack = () => host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!;
    expect(stack().hidden).toBe(true);
    expect(stack().getAttribute("data-agent-screen-stack-narrow")).toBe("true");
    expect(usePreviewSessionStack.getState().narrow).toBe(true);

    // Widening pane restores stack visibility.
    paneWidth = 1500;
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1500 });
    await act(async () => {
      window.dispatchEvent(new Event("resize"));
    });

    expect(stack().hidden).toBe(false);
    expect(stack().getAttribute("data-agent-screen-stack-narrow")).toBeNull();
    expect(usePreviewSessionStack.getState().narrow).toBe(false);
  });
});
