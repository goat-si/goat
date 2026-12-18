// @vitest-environment jsdom
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it } from "vite-plus/test";

import { Pane, PaneVisibilityProvider, usePaneVisible } from "./paneVisibility";
import { useSyncExternalStoreWhileVisible } from "./useSyncExternalStoreWhileVisible";

function makeStore(initial: number) {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot: () => value,
    set(next: number) {
      value = next;
      for (const listener of Array.from(listeners)) listener();
    },
    listenerCount: () => listeners.size,
  };
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});

function mountPane(child: ReactNode) {
  const root = createRoot(document.createElement("div"));
  // The same child element on every render, so only store and pane changes re-render it.
  const render = (visible: boolean) =>
    act(() => root.render(<PaneVisibilityProvider visible={visible}>{child}</PaneVisibilityProvider>));
  return { render, unmount: () => act(() => root.unmount()) };
}

describe("useSyncExternalStoreWhileVisible", () => {
  it("renders nothing while its pane is hidden and renders once with the latest value on return", () => {
    const store = makeStore(0);
    let renders = 0;
    let shown = -1;
    function Reader() {
      shown = useSyncExternalStoreWhileVisible(store.subscribe, store.getSnapshot);
      renders += 1;
      return null;
    }
    const pane = mountPane(<Reader />);
    pane.render(true);
    expect(shown).toBe(0);
    expect(store.listenerCount()).toBe(1);
    const visibleRenders = renders;

    act(() => store.set(1));
    expect(shown).toBe(1);
    expect(renders).toBe(visibleRenders + 1);

    pane.render(false);
    expect(renders, "hiding the pane re-renders nothing").toBe(visibleRenders + 1);
    expect(store.listenerCount(), "a hidden pane drops its subscription").toBe(0);
    for (let tick = 2; tick <= 40; tick += 1) act(() => store.set(tick));
    expect(renders, "39 store changes while hidden").toBe(visibleRenders + 1);
    expect(shown).toBe(1);

    pane.render(true);
    expect(shown).toBe(40);
    expect(renders, "one catch-up render on return").toBe(visibleRenders + 2);
    expect(store.listenerCount()).toBe(1);

    // Hiding and showing again with nothing changed renders nothing.
    pane.render(false);
    pane.render(true);
    expect(renders).toBe(visibleRenders + 2);
    pane.unmount();
    expect(store.listenerCount()).toBe(0);
  });

  it("can keep listening while hidden and still render only once on return", () => {
    const store = makeStore(0);
    let renders = 0;
    let shown = -1;
    function Reader() {
      shown = useSyncExternalStoreWhileVisible(
        store.subscribe,
        store.getSnapshot,
        store.getSnapshot,
        "hold",
      );
      renders += 1;
      return null;
    }
    const pane = mountPane(<Reader />);
    pane.render(true);
    const visibleRenders = renders;
    pane.render(false);
    for (let tick = 1; tick <= 25; tick += 1) act(() => store.set(tick));
    expect(store.listenerCount(), "held subscriptions stay").toBe(1);
    expect(renders).toBe(visibleRenders);
    expect(shown).toBe(0);
    pane.render(true);
    expect(shown).toBe(25);
    expect(renders).toBe(visibleRenders + 1);
    pane.render(false);
    pane.render(true);
    expect(renders, "no change while hidden, no render on return").toBe(visibleRenders + 1);
    pane.unmount();
    expect(store.listenerCount()).toBe(0);
  });

  it("is plain useSyncExternalStore outside a pane", () => {
    const store = makeStore(5);
    let shown = -1;
    function Reader() {
      shown = useSyncExternalStoreWhileVisible(store.subscribe, store.getSnapshot);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(<Reader />));
    act(() => store.set(6));
    expect(shown).toBe(6);
    act(() => root.unmount());
  });
});

describe("PaneVisibilityProvider", () => {
  it("never revives a subscription that an earlier catch-up removed", () => {
    const pane = new Pane(true);
    const store = makeStore(0);
    let stopSecond: () => void = () => undefined;
    const stopFirst = pane.gate(store.subscribe)(() => stopSecond());
    stopSecond = pane.gate(store.subscribe)(() => undefined);
    expect(store.listenerCount()).toBe(2);
    pane.setVisible(false);
    expect(store.listenerCount()).toBe(0);
    // Showing runs the first catch-up, which unsubscribes the second before its turn.
    pane.setVisible(true);
    expect(store.listenerCount(), "only the first subscription comes back").toBe(1);
    stopFirst();
    expect(store.listenerCount()).toBe(0);
  });

  it("hides a pane nested in a hidden pane and keeps component state across hide and show", () => {
    const seen: boolean[] = [];
    let mounts = 0;
    function Probe() {
      seen.push(usePaneVisible());
      return null;
    }
    function Mount() {
      useState(() => {
        mounts += 1;
        return mounts;
      });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    const inner = (
      <PaneVisibilityProvider visible>
        <Probe />
        <Mount />
      </PaneVisibilityProvider>
    );
    const render = (outer: boolean) =>
      act(() => root.render(<PaneVisibilityProvider visible={outer}>{inner}</PaneVisibilityProvider>));
    render(true);
    expect(seen.at(-1)).toBe(true);
    render(false);
    expect(seen.at(-1), "inner pane under a hidden outer pane").toBe(false);
    render(true);
    expect(seen.at(-1)).toBe(true);
    expect(mounts, "hiding never remounts the pane").toBe(1);
    act(() => root.unmount());
  });
});
