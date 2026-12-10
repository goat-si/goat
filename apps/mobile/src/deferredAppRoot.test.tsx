// @vitest-environment jsdom
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { createDeferredAppRoot } from "./deferredAppRoot";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MOBILE_ROOT = NodePath.resolve(__dirname, "..");

describe("deferred mobile App cold-start bootstrap", () => {
  let container: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(() => {
    if (root) {
      act(() => {
        root?.unmount();
      });
      root = null;
    }
    container?.remove();
    container = null;
  });

  it("index.ts does not statically import ./src/App and holds native splash eagerly", () => {
    const entrySource = NodeFS.readFileSync(NodePath.join(MOBILE_ROOT, "index.ts"), "utf8");
    expect(entrySource).not.toMatch(/^\s*import\s+[^;]*["']\.\/src\/App["']/mu);
    expect(entrySource).toMatch(/require\(\s*["']\.\/src\/App["']\s*\)/u);
    expect(entrySource).toMatch(/preventAutoHideAsync\(/u);
    expect(entrySource).toMatch(/registerRootComponent\(/u);
  });

  it("defers loadApp past initial Frame-0 mount and renders App after the scheduled frame", () => {
    const callbacks: Array<() => void> = [];
    const cancel = vi.fn();
    let idCounter = 0;
    const schedule = vi.fn((cb: () => void) => {
      callbacks.push(cb);
      idCounter += 1;
      return idCounter;
    });

    const FakeApp = () => <div data-testid="loaded-app">loaded</div>;
    const loadApp = vi.fn(() => FakeApp);

    const DeferredRoot = createDeferredAppRoot({ loadApp, schedule, cancel });
    // Module creation itself never evaluates App.
    expect(loadApp).not.toHaveBeenCalled();

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    act(() => {
      root?.render(<DeferredRoot />);
    });

    // Frame 0 renders an empty shell without evaluating App yet.
    expect(loadApp).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="loaded-app"]')).toBeNull();
    expect(schedule).toHaveBeenCalledTimes(1);

    act(() => {
      const next = callbacks.shift();
      next?.();
    });

    expect(loadApp).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-testid="loaded-app"]')?.textContent).toBe("loaded");
  });

  it("cancels scheduled load if unmounted before the deferred frame fires", () => {
    const callbacks: Array<() => void> = [];
    const cancel = vi.fn();
    const schedule = vi.fn((cb: () => void) => {
      callbacks.push(cb);
      return 42;
    });
    const loadApp = vi.fn(() => () => null);
    const DeferredRoot = createDeferredAppRoot({ loadApp, schedule, cancel });

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    act(() => {
      root?.render(<DeferredRoot />);
    });
    expect(loadApp).not.toHaveBeenCalled();

    act(() => {
      root?.unmount();
    });
    root = null;

    expect(cancel).toHaveBeenCalledWith(42);
    // Even if a scheduler invokes a stale callback, unmount guard keeps loadApp uncalled.
    callbacks.shift()?.();
    expect(loadApp).not.toHaveBeenCalled();
  });

  it("propagates fatal App module load errors instead of swallowing them behind the splash", () => {
    const callbacks: Array<() => void> = [];
    const schedule = (cb: () => void) => {
      callbacks.push(cb);
      return 1;
    };
    const boom = new Error("simulated App module load failure");
    const loadApp = vi.fn(() => {
      throw boom;
    });
    const DeferredRoot = createDeferredAppRoot({ loadApp, schedule, cancel: vi.fn() });

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    act(() => {
      root?.render(<DeferredRoot />);
    });

    expect(() => {
      act(() => {
        callbacks.shift()?.();
      });
    }).toThrow(boom);
  });
});
