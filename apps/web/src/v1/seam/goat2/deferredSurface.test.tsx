// @vitest-environment jsdom
// P4-C deferredSurface: a deferred chunk that fails to load stays inside its surface (with a retry) when it has a
// `failed` view, otherwise reaches the screen's error boundary as a lazy route would; a failure is never cached.
import { act, Component, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { deferredSurface } from "./deferredSurface.ts";

class Boundary extends Component<{ readonly children: ReactNode }, { readonly error: Error | null }> {
  override state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) { return { error }; }
  override render() { return this.state.error ? <p data-boundary="">{this.state.error.message}</p> : this.props.children; }
}

const chunkError = () => new Error("Failed to fetch dynamically imported module: /assets/V1ThreadRightPanel-x.js");
const Panel = ({ label }: { readonly label: string }) => <p data-panel="">panel:{label}</p>;
const Failed = ({ label, retry }: { readonly label: string; readonly retry: () => void }) => <button type="button" data-failed="" onClick={retry}>failed:{label}</button>;
const flush = () => act(async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); });

let node: HTMLDivElement;
beforeEach(() => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  node = document.createElement("div");
  document.body.append(node);
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => { vi.restoreAllMocks(); document.body.innerHTML = ""; });

it("a chunk that fails to load shows the failed view in place, keeps the screen, and Retry loads it", async () => {
  const load = vi.fn<() => Promise<typeof Panel>>().mockRejectedValueOnce(chunkError()).mockResolvedValueOnce(Panel);
  const Deferred = deferredSurface(load, { failed: Failed });
  const root = createRoot(node);
  act(() => root.render(<Boundary><p data-composer="">composer</p><Deferred label="t1" /></Boundary>));
  await flush();
  expect(node.querySelector("[data-boundary]")).toBeNull();
  expect(node.querySelector("[data-composer]")?.textContent).toBe("composer");
  expect(node.querySelector("[data-failed]")?.textContent).toBe("failed:t1");

  act(() => (node.querySelector("[data-failed]") as HTMLButtonElement).click());
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:t1");
  expect(node.querySelector("[data-composer]")).not.toBeNull();
  act(() => root.unmount());
});

it("without a failed view the load error reaches the screen's error boundary, and is not cached", async () => {
  const load = vi.fn<() => Promise<typeof Panel>>().mockRejectedValueOnce(chunkError()).mockResolvedValueOnce(Panel);
  const Deferred = deferredSurface(load);
  const root = createRoot(node);
  act(() => root.render(<Boundary><Deferred label="fleet" /></Boundary>));
  await flush();
  expect(node.querySelector("[data-boundary]")?.textContent).toContain("Failed to fetch dynamically imported module");
  await expect(Deferred.preload()).resolves.toBeUndefined();
  expect(load).toHaveBeenCalledTimes(2);
  act(() => root.unmount());
});

it("a preloaded surface renders in its first render", async () => {
  const Deferred = deferredSurface(async () => Panel);
  await Deferred.preload();
  const root = createRoot(node);
  act(() => root.render(<Deferred label="ready" />));
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:ready");
  act(() => root.unmount());
});
