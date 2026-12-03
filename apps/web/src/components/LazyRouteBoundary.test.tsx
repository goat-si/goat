// @vitest-environment jsdom
import { act, lazy, Suspense, useEffect, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { browserRecoveryRoute, isChunkLoadError, LazyRouteBoundary, LazyRouteLoaded, workspaceRecoveryRoute } from "./LazyRouteBoundary.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  sessionStorage.clear();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });

function Fail({ error }: { error: Error }): never { throw error; }

describe("lazy route recovery", () => {
  it("preserves a healthy mounted child across workspace routes and resets an error on navigation", () => {
    const unmounted = vi.fn();
    function Pane({ route, fail }: { route: string; fail: boolean }) {
      const [value, setValue] = useState(0);
      useEffect(() => () => unmounted(), []);
      if (fail) throw new Error("pane crashed");
      return <button onClick={() => setValue(value + 1)}>{route}: {value}</button>;
    }
    const render = (route: string, fail = false) => root.render(
      <LazyRouteBoundary route={route}><Pane route={route} fail={fail} /></LazyRouteBoundary>,
    );
    act(() => render("thread-a"));
    const button = container.querySelector("button")!;
    act(() => button.click());
    act(() => render("thread-b"));
    expect(container.querySelector("button")).toBe(button);
    expect(button.textContent).toBe("thread-b: 1");
    expect(unmounted).not.toHaveBeenCalled();

    act(() => render("thread-b", true));
    expect(container.querySelector("[data-error-boundary-details]")?.textContent).toContain("pane crashed");
    act(() => render("thread-b"));
    expect(container.querySelector("[data-root-error-boundary]")).not.toBeNull();
    act(() => render("thread-c"));
    expect(container.textContent).toBe("thread-c: 0");
  });

  it("recognizes browser, Vite and chunk loader failures without treating ordinary errors as chunks", () => {
    for (const message of ["Failed to fetch dynamically imported module: /assets/old.js", "error loading dynamically imported module: /old.js", "Importing a module script failed.", "Loading chunk 42 failed.", "Unable to preload CSS for /assets/old.css"]) {
      expect(isChunkLoadError(new TypeError(message))).toBe(true);
    }
    const named = new Error("missing asset"); named.name = "ChunkLoadError";
    expect(isChunkLoadError(named)).toBe(true);
    expect(isChunkLoadError(new Error("render failed"))).toBe(false);
  });

  it("reloads only once until the lazy content successfully mounts, and offers manual reload", () => {
    const reload = vi.fn();
    const error = new TypeError("Failed to fetch dynamically imported module: /assets/old.js");
    const fail = (key: string) => <LazyRouteBoundary key={key} route="settings" reload={reload}><Fail error={error} /></LazyRouteBoundary>;
    act(() => root.render(fail("first")));
    expect(reload).toHaveBeenCalledTimes(1);
    act(() => root.render(fail("second")));
    expect(reload).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("could not be loaded");
    act(() => container.querySelector("button")!.click());
    expect(reload).toHaveBeenCalledTimes(2);
    act(() => root.render(<LazyRouteBoundary key="success" route="settings" reload={reload}><LazyRouteLoaded route="settings" /></LazyRouteBoundary>));
    act(() => root.render(fail("third")));
    expect(reload).toHaveBeenCalledTimes(3);
  });

  it("recovers an ordinary pane render error without reloading", () => {
    const reload = vi.fn();
    let fails = true;
    function Pane() { return fails ? <Fail error={new Error("ordinary failure")} /> : <div>pane recovered</div>; }
    act(() => root.render(<LazyRouteBoundary route="test" reload={reload}><Pane /></LazyRouteBoundary>));
    expect(container.querySelector("[data-error-boundary-details]")?.textContent).toContain("ordinary failure");
    fails = false;
    act(() => container.querySelector<HTMLButtonElement>("[data-error-boundary-retry]")!.click());
    expect(container.textContent).toBe("pane recovered");
    expect(reload).not.toHaveBeenCalled();
  });

  it("keys workspace destinations and browser tabs separately", () => {
    const ui = { mode: "settings", botId: "main", threadId: null, panelThreadId: null };
    expect(workspaceRecoveryRoute(ui, "/settings/a")).not.toBe(workspaceRecoveryRoute(ui, "/settings/b"));
    expect(workspaceRecoveryRoute({ ...ui, mode: "threads", threadId: "one" }, null)).not.toBe(workspaceRecoveryRoute({ ...ui, mode: "threads", threadId: "two" }, null));
    expect(workspaceRecoveryRoute({ ...ui, mode: "bots", panelThreadId: "one" }, null)).not.toBe(workspaceRecoveryRoute({ ...ui, mode: "bots", panelThreadId: "two" }, null));
    expect(workspaceRecoveryRoute({ ...ui, mode: "bots", botId: "one" }, null)).not.toBe(workspaceRecoveryRoute({ ...ui, mode: "bots", botId: "two" }, null));
    expect(browserRecoveryRoute("thread", "a")).not.toBe(browserRecoveryRoute("thread", "b"));
    expect(browserRecoveryRoute("a", "tab")).not.toBe(browserRecoveryRoute("b", "tab"));
  });

  it.each([
    ["settings", workspaceRecoveryRoute({ mode: "settings", botId: "main", threadId: null, panelThreadId: null }, "/settings/appearance")],
    ["browser tab", browserRecoveryRoute("thread", "tab")],
  ])("retains the %s guard while suspended, then clears it on successful mount", async (_name, route) => {
    const reload = vi.fn();
    const error = new Error("Failed to fetch dynamically imported module: /assets/old.js");
    const fail = (key: string) => <LazyRouteBoundary key={key} route={route} reload={reload}><Fail error={error} /></LazyRouteBoundary>;
    act(() => root.render(fail("first")));
    expect(reload).toHaveBeenCalledTimes(1);
    let resolve!: (value: { default: () => ReactNode }) => void;
    const promise = new Promise<{ default: () => ReactNode }>((done) => { resolve = done; });
    const Pending = lazy(() => promise);
    act(() => root.render(<LazyRouteBoundary key="pending" route={route} reload={reload}><Suspense fallback={<div>loading</div>}><Pending /><LazyRouteLoaded route={route} /></Suspense></LazyRouteBoundary>));
    expect(container.textContent).toBe("loading");
    expect(sessionStorage.getItem(`goat2:chunk-reload:${route}`)).toBe("1");
    await act(async () => { resolve({ default: () => <div>ready</div> }); await promise; });
    expect(container.textContent).toBe("ready");
    expect(sessionStorage.getItem(`goat2:chunk-reload:${route}`)).toBeNull();
    act(() => root.render(fail("later")));
    expect(reload).toHaveBeenCalledTimes(2);
  });
});
