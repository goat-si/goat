// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UsageSidebar } from "./UsageSidebar.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let unmount: (() => void) | null = null;

afterEach(() => {
  unmount?.();
  unmount = null;
});

function mountSidebar(props: Parameters<typeof UsageSidebar>[0]) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => {
    root.render(<UsageSidebar {...props} />);
  });
  return {
    container,
    rerender(next: Parameters<typeof UsageSidebar>[0]) {
      act(() => {
        root.render(<UsageSidebar {...next} />);
      });
    },
  };
}

describe("UsageSidebar", () => {
  it("collapses providers no machine has set up into one Not set up row that opens Providers", () => {
    const onSelectProvider = vi.fn();
    const onOpenProviderSettings = vi.fn();
    const props: Parameters<typeof UsageSidebar>[0] = {
      tab: "remaining",
      onTabChange: vi.fn(),
      providers: [
        { kind: "codex", driver: "codex", label: "Codex", accountCount: 2, machineCount: 8, setUp: true },
        { kind: "claude", driver: "claudeAgent", label: "Claude Code", accountCount: 0, machineCount: 0, setUp: false },
        { kind: "grok", driver: "grok", label: "Grok Build", accountCount: 0, machineCount: 0, setUp: true },
        { kind: "pi", driver: "pi", label: "Pi", accountCount: 0, machineCount: 0, setUp: false },
      ],
      selectedProvider: null,
      onSelectProvider,
      machines: [],
      selectedMachineId: null,
      onSelectMachine: vi.fn(),
      onOpenProviderSettings,
    };
    const { container, rerender } = mountSidebar(props);

    // Signed in somewhere but no reading yet (Grok) stays listed; installed nowhere (Claude Code, Pi) collapses.
    expect(container.querySelector('[data-usage-nav-provider="codex"]')?.textContent).toContain("2");
    expect(container.querySelector('[data-usage-nav-provider="grok"]')).not.toBeNull();
    expect(container.querySelector('[data-usage-nav-provider="claude"]')).toBeNull();
    expect(container.querySelector('[data-usage-nav-provider="pi"]')).toBeNull();
    const notSetUp = container.querySelector<HTMLButtonElement>("[data-usage-nav-not-set-up]");
    expect(notSetUp?.textContent).toBe("Not set up2");
    // The hint is the app tooltip (HintTooltip), not a native title; screen readers still get it as a description.
    expect(notSetUp?.hasAttribute("title")).toBe(false);
    expect(notSetUp?.getAttribute("aria-description")).toBe("Not set up on any machine: Claude Code, Pi. Open Providers to set them up.");
    expect(notSetUp?.hasAttribute("aria-pressed")).toBe(false);
    expect(container.querySelector('[data-usage-nav-provider="all"]')?.textContent).toContain("2");
    act(() => notSetUp?.click());
    expect(onOpenProviderSettings).toHaveBeenCalledTimes(1);
    expect(onSelectProvider).not.toHaveBeenCalled();

    // A selected provider keeps its row so the filter can be cleared.
    rerender({ ...props, selectedProvider: "claude" });
    expect(container.querySelector('[data-usage-nav-provider="claude"]')).not.toBeNull();
    expect(container.querySelector("[data-usage-nav-not-set-up]")?.textContent).toBe("Not set up1");
  });
});
