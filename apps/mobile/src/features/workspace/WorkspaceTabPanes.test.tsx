// @vitest-environment jsdom
import { act, createElement, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));

import { WorkspaceTabPanes } from "./WorkspaceTabPanes";
import { usePaneVisible } from "../../lib/paneVisibility";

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

  it("mounts prewarm tabs hidden one per idle period, without running their effects until selected", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const idle: (() => void)[] = [];
    vi.stubGlobal("requestIdleCallback", (callback: () => void) => idle.push(callback));
    vi.stubGlobal("cancelIdleCallback", () => undefined);
    const container = document.createElement("div");
    const root = createRoot(container);

    let nextInstanceId = 1;
    const effects: string[] = [];
    function TabBody(props: { readonly tab: Tab }) {
      const [instanceId] = useState(() => nextInstanceId++);
      useEffect(() => {
        effects.push(props.tab);
      }, [props.tab]);
      return createElement("div", { "data-tab": props.tab, "data-instance": String(instanceId) });
    }
    const renderPanes = async (selected: Tab, resetKey = "light") => {
      await act(async () => {
        root.render(
          createElement(WorkspaceTabPanes<Tab>, {
            tabs: TABS,
            selected,
            resetKey,
            prewarm: ["threads", "bots"],
            renderTab: (tab) => createElement(TabBody, { tab }),
          }),
        );
      });
    };
    const instance = (tab: Tab) =>
      container.querySelector(`[data-tab="${tab}"]`)?.getAttribute("data-instance") ?? null;

    // Frame 0 shows only the selected tab; the prewarm waits for idle.
    await renderPanes("inbox");
    expect([instance("inbox"), instance("threads"), instance("bots")]).toEqual(["1", null, null]);
    expect(idle).toHaveLength(1);
    await act(async () => idle.shift()!());
    const threads = instance("threads");
    expect(threads).not.toBeNull();
    expect(instance("bots")).toBeNull();
    expect(idle).toHaveLength(1);
    await act(async () => idle.shift()!());
    const bots = instance("bots");
    expect(bots).not.toBeNull();
    expect(instance("library")).toBeNull();
    // Hidden panes run no effects, so a prewarmed tab doesn't act as if it was opened.
    expect(effects).toEqual(["inbox"]);

    // Selecting a prewarmed tab shows the instance it already built.
    await renderPanes("threads");
    expect(instance("threads")).toBe(threads);
    expect(effects).toEqual(["inbox", "threads"]);
    // Nothing is left to prewarm, so nothing more is scheduled.
    expect(idle).toHaveLength(0);

    // A theme reset evicts hidden prewarmed panes, then prewarms again when idle.
    await renderPanes("threads", "dark");
    expect(instance("bots")).toBeNull();
    expect(idle).toHaveLength(1);
    await act(async () => idle.shift()!());
    expect(instance("bots")).not.toBeNull();
    expect(instance("bots")).not.toBe(bots);

    act(() => root.unmount());
    vi.unstubAllGlobals();
  });

  it("tells each pane whether it is shown, so hidden tabs keep state but stop their clocks", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    let nextInstanceId = 1;
    function TabBody(props: { readonly tab: Tab }) {
      const [instanceId] = useState(() => nextInstanceId++);
      const visible = usePaneVisible();
      return createElement("div", {
        "data-tab": props.tab,
        "data-instance": String(instanceId),
        "data-visible": String(visible),
      });
    }
    const renderPanes = async (selected: Tab) => {
      await act(async () => {
        root.render(
          createElement(WorkspaceTabPanes<Tab>, {
            tabs: TABS,
            selected,
            renderTab: (tab) => createElement(TabBody, { tab }),
          }),
        );
      });
    };
    const pane = (tab: Tab) => container.querySelector(`[data-tab="${tab}"]`);

    await renderPanes("bots");
    await renderPanes("library");
    const botsInstance = pane("bots")?.getAttribute("data-instance");
    // The hidden Bots pane re-renders at idle priority inside Activity; flush it before reading.
    await act(async () => undefined);
    expect(pane("library")?.getAttribute("data-visible")).toBe("true");
    expect(pane("bots")?.getAttribute("data-visible")).toBe("false");

    await renderPanes("bots");
    expect(pane("bots")?.getAttribute("data-visible")).toBe("true");
    expect(pane("bots")?.getAttribute("data-instance")).toBe(botsInstance);
    act(() => root.unmount());
  });
});
