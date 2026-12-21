// @vitest-environment jsdom
import { act, memo } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { V1TooltipProvider } from "../../surfaces.shell.ts";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "./tooltip.tsx";
import { ShellTooltipProvider } from "./tooltipConfig.tsx";

afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("ShellTooltipProvider decoupling", () => {
  it("exports ShellTooltipProvider from surfaces.shell.ts instead of Base UI's stateful TooltipProvider", () => {
    expect(V1TooltipProvider).toBe(ShellTooltipProvider);
    expect(V1TooltipProvider).not.toBe(TooltipProvider);
  });

  it("does not re-render shell siblings or couple unrelated tooltips into a shared instant-phase delay group", async () => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    let siblingRenders = 0;
    const ShellSibling = memo(function ShellSibling() {
      siblingRenders += 1;
      return <div data-testid="shell-sibling">shell</div>;
    });

    await act(async () => {
      root.render(
        <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
          <ShellSibling />
          <Tooltip>
            <TooltipTrigger render={<button type="button" data-testid="tip-a">A</button>} />
            <TooltipPopup>Tooltip A</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger render={<button type="button" data-testid="tip-b">B</button>} />
            <TooltipPopup>Tooltip B</TooltipPopup>
          </Tooltip>
        </V1TooltipProvider>,
      );
    });

    expect(siblingRenders).toBe(1);
    const tipA = container.querySelector<HTMLButtonElement>('[data-testid="tip-a"]')!;
    const tipB = container.querySelector<HTMLButtonElement>('[data-testid="tip-b"]')!;

    // Focus opens Tooltip A immediately without re-rendering the shell sibling.
    await act(async () => {
      tipA.focus();
    });
    expect(document.querySelector('[data-slot="tooltip-popup"]')?.textContent).toContain("Tooltip A");
    expect(siblingRenders).toBe(1);

    // Moving hover to unrelated Tooltip B after closing A must NOT trigger shell sibling re-renders
    // and must NOT open B instantaneously via a shell-wide FloatingDelayGroup.
    await act(async () => {
      tipA.blur();
      tipB.dispatchEvent(new PointerEvent("pointerenter", { bubbles: true, pointerType: "mouse" }));
      tipB.dispatchEvent(new MouseEvent("mouseenter", { bubbles: true }));
      tipB.dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    });
    expect(siblingRenders).toBe(1);
    // Before the 120ms configured delay, Tooltip B should not be forced open by an instant delay group.
    await act(async () => {
      vi.advanceTimersByTime(40);
    });
    const popupBeforeDelay = document.querySelector('[data-slot="tooltip-popup"]');
    expect(popupBeforeDelay?.textContent ?? "").not.toContain("Tooltip B");
    expect(siblingRenders).toBe(1);

    // After the 120ms delay from ShellTooltipProvider (far below Base UI's 600ms default), Tooltip B opens.
    await act(async () => {
      vi.advanceTimersByTime(120);
    });
    expect(document.querySelector('[data-slot="tooltip-popup"]')?.textContent).toContain("Tooltip B");
    expect(siblingRenders).toBe(1);

    await act(async () => root.unmount());
    container.remove();
  });

  it("lets local TooltipProvider inherit shell defaults when delay props are omitted", async () => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
          <TooltipProvider>
            <Tooltip>
              <TooltipTrigger render={<button type="button" data-testid="local-tip">Local</button>} />
              <TooltipPopup>Local Tooltip</TooltipPopup>
            </Tooltip>
          </TooltipProvider>
        </V1TooltipProvider>,
      );
    });

    const btn = container.querySelector<HTMLButtonElement>('[data-testid="local-tip"]')!;
    await act(async () => {
      btn.dispatchEvent(new PointerEvent("pointerenter", { bubbles: true, pointerType: "mouse" }));
      btn.dispatchEvent(new MouseEvent("mouseenter", { bubbles: true }));
      btn.dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
      vi.advanceTimersByTime(150);
    });
    expect(document.querySelector('[data-slot="tooltip-popup"]')?.textContent).toContain("Local Tooltip");

    await act(async () => root.unmount());
    container.remove();
  });
});
