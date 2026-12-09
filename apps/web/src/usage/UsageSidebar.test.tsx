// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UsageSidebar } from "./UsageSidebar.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const CHECKED_AT = "2026-12-07T11:58:00.000Z";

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
  it("switches view, filters providers, scopes machines, and opens Providers settings", () => {
    const onTabChange = vi.fn();
    const onSelectProvider = vi.fn();
    const onSelectMachine = vi.fn();
    const onOpenProviderSettings = vi.fn();

    const baseProps: Parameters<typeof UsageSidebar>[0] = {
      tab: "remaining",
      onTabChange,
      providers: [
        { kind: "antigravity", driver: "antigravity", label: "Antigravity", accountCount: 4, machineCount: 20, setUp: true },
        { kind: "codex", driver: "codex", label: "Codex", accountCount: 2, machineCount: 8, setUp: true },
      ],
      selectedProvider: null,
      onSelectProvider,
      machines: [
        {
          nodeId: "local",
          name: "jun's MacBook Pro",
          isLocal: true,
          state: "online",
          online: true,
          lastSeenAt: null,
          feedStatus: "live",
          refusal: null,
          signedInAccountCount: 2,
          reportingProviderCount: 2,
        },
        {
          nodeId: "cc-01",
          name: "cc-01",
          isLocal: false,
          state: "online",
          online: true,
          lastSeenAt: CHECKED_AT,
          feedStatus: "live",
          refusal: null,
          signedInAccountCount: 1,
          reportingProviderCount: 1,
        },
        {
          nodeId: "cc-02",
          name: "cc-02",
          isLocal: false,
          state: "offline",
          online: false,
          lastSeenAt: CHECKED_AT,
          feedStatus: "offline",
          refusal: null,
          signedInAccountCount: 0,
          reportingProviderCount: 0,
        },
      ],
      selectedMachineId: null,
      onSelectMachine,
      onOpenProviderSettings,
    };

    const { container, rerender } = mountSidebar(baseProps);

    expect(container.querySelector('[data-usage-sidebar=""]')).not.toBeNull();
    expect(container.querySelector('[data-sidebar=""]')).not.toBeNull();
    expect(container.querySelector('[data-usage-nav-machine="all"]')?.textContent).toContain("All machines (3)");
    expect(container.querySelectorAll('[data-usage-machine-dot="online"]')).toHaveLength(2);
    expect(container.querySelectorAll('[data-usage-machine-dot="offline"]')).toHaveLength(1);

    // Switch view to Tokens & cost
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-nav-view="tokens"]')?.click();
    });
    expect(onTabChange).toHaveBeenCalledWith("tokens");

    // Filter to Antigravity
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-nav-provider="antigravity"]')?.click();
    });
    expect(onSelectProvider).toHaveBeenCalledWith("antigravity");

    // Clicking the already-selected provider toggles back to All providers (null)
    rerender({ ...baseProps, selectedProvider: "antigravity" });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-nav-provider="antigravity"]')?.click();
    });
    expect(onSelectProvider).toHaveBeenLastCalledWith(null);

    // Scope to cc-01
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-nav-machine="cc-01"]')?.click();
    });
    expect(onSelectMachine).toHaveBeenCalledWith("cc-01");

    // Return to All machines
    rerender({ ...baseProps, selectedMachineId: "cc-01" });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-nav-machine="all"]')?.click();
    });
    expect(onSelectMachine).toHaveBeenLastCalledWith(null);

    // Open Providers settings
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-usage-configure-providers=""]')?.click();
    });
    expect(onOpenProviderSettings).toHaveBeenCalledTimes(1);
  });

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
