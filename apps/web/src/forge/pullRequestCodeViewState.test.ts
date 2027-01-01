// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePullRequestCodeViewerBindings, usePullRequestCodeViewState } from "./pullRequestCodeViewState.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement, root: Root;

beforeEach(() => { container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });

describe("pullRequestCodeViewState persistence and scroll restore", () => {
  it("persists ignoreWhitespace, fold choices, and scroll position across unmount/remount while ignoring zero-height scroll resets", () => {
    let latestState!: ReturnType<typeof usePullRequestCodeViewState>;
    let latestBindings!: ReturnType<typeof usePullRequestCodeViewerBindings<unknown>>;
    const reveal = { attach: vi.fn(), flush: vi.fn() };
    function Harness({ scope }: { scope: string }) {
      latestState = usePullRequestCodeViewState(scope);
      latestBindings = usePullRequestCodeViewerBindings({ scope, settled: true, loadMore: null, reveal });
      return null;
    }

    const scope = "github.com/goat-si/goat#9001:all";
    act(() => root.render(createElement(Harness, { scope })));
    const scrollToA = vi.fn();
    const instanceA = { getHeight: () => 500, getScrollHeight: () => 2500 };
    act(() => {
      latestBindings.attachViewer({ getInstance: () => instanceA, scrollTo: scrollToA } as never);
      latestState.setIgnoreWhitespace(true);
      latestState.setFoldOverride("folded");
      latestState.setFoldChoices(new Map([["src/alpha.ts", false]]));
      latestBindings.handleCodeScroll(320, instanceA);
    });

    // Off-flow zero-height scroll event must not overwrite saved scroll position.
    const collapsedInstance = { getHeight: () => 0, getScrollHeight: () => 0 };
    act(() => {
      latestBindings.attachViewer({ getInstance: () => collapsedInstance, scrollTo: scrollToA } as never);
      latestBindings.handleCodeScroll(0, collapsedInstance);
    });

    act(() => root.unmount());
    root = createRoot(container);
    act(() => root.render(createElement(Harness, { scope })));
    const scrollToB = vi.fn();
    const instanceB = { getHeight: () => 500, getScrollHeight: () => 2500 };
    act(() => {
      latestBindings.attachViewer({ getInstance: () => instanceB, scrollTo: scrollToB } as never);
      latestBindings.flushViewer();
    });

    expect(latestState.ignoreWhitespace).toBe(true);
    expect(latestState.foldOverride).toBe("folded");
    expect(latestState.foldChoices.get("src/alpha.ts")).toBe(false);
    expect(scrollToB).toHaveBeenCalledWith({ type: "position", position: 352 });
  });
});
