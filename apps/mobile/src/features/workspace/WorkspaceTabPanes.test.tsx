// @vitest-environment jsdom
import { act, createElement, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));

import { WorkspaceTabPanes } from "./WorkspaceTabPanes";

const TABS = ["bots", "threads", "inbox", "library"] as const;
type Tab = (typeof TABS)[number];

describe("WorkspaceTabPanes", () => {
  it("keeps hidden tabs mounted within the same theme, and evicts hidden tabs when resetKey changes", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    let nextInstanceId = 1;
    function TabBody(props: { readonly tab: Tab }) {
      const [instanceId] = useState(() => nextInstanceId++);
      return createElement(
        "div",
        { "data-tab": props.tab, "data-instance": String(instanceId) },
        props.tab,
      );
    }

    const renderPanes = async (selected: Tab, resetKey: string) => {
      await act(async () => {
        root.render(
          createElement(WorkspaceTabPanes<Tab>, {
            tabs: TABS,
            selected,
            resetKey,
            renderTab: (tab) => createElement(TabBody, { tab }),
          }),
        );
      });
    };

    // Visit bots -> threads -> back to bots in Light mode: both panes stay mounted with same instance IDs.
    await renderPanes("bots", "light:default:0");
    const botsInstanceLight = container
      .querySelector('[data-tab="bots"]')
      ?.getAttribute("data-instance");
    await renderPanes("threads", "light:default:0");
    const threadsInstanceLight = container
      .querySelector('[data-tab="threads"]')
      ?.getAttribute("data-instance");
    await renderPanes("bots", "light:default:0");
    expect(container.querySelector('[data-tab="bots"]')?.getAttribute("data-instance")).toBe(
      botsInstanceLight,
    );
    expect(container.querySelector('[data-tab="threads"]')?.getAttribute("data-instance")).toBe(
      threadsInstanceLight,
    );

    // Switch theme to Dark while on bots: active bots pane stays mounted, hidden threads pane is evicted
    // so it remounts fresh with Dark styles on next visit instead of keeping stale Light styles.
    await renderPanes("bots", "dark:default:0");
    expect(container.querySelector('[data-tab="bots"]')?.getAttribute("data-instance")).toBe(
      botsInstanceLight,
    );
    expect(container.querySelector('[data-tab="threads"]')).toBeNull();

    // Visiting threads in Dark mode mounts a brand-new instance.
    await renderPanes("threads", "dark:default:0");
    const threadsInstanceDark = container
      .querySelector('[data-tab="threads"]')
      ?.getAttribute("data-instance");
    expect(threadsInstanceDark).not.toBeNull();
    expect(threadsInstanceDark).not.toBe(threadsInstanceLight);

    // Simultaneous theme change + switch to a previously hidden tab forces a fresh remount of that tab.
    await renderPanes("bots", "light:default:0");
    const botsInstanceAfterSimultaneousSwitch = container
      .querySelector('[data-tab="bots"]')
      ?.getAttribute("data-instance");
    expect(botsInstanceAfterSimultaneousSwitch).not.toBeNull();
    expect(botsInstanceAfterSimultaneousSwitch).not.toBe(botsInstanceLight);
    expect(container.querySelector('[data-tab="threads"]')).toBeNull();

    act(() => root.unmount());
  });
});
