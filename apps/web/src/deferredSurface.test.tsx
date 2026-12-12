// @vitest-environment jsdom
// P4-C deferredSurface: a deferred chunk that fails to load stays inside its surface (with a retry) when it has a
// `failed` view, otherwise reaches the screen's error boundary as a lazy route would; a failure is never cached.
// P14-5 Gap 1: the route boundary then reloads the page once, and only that surface rendering clears the guard.
import { act, Component, lazy, Suspense, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { deferredSurface } from "./deferredSurface.ts";
import { DeferredLoadFailedToast } from "./DeferredLoadFailed.tsx";
import { LazyRouteBoundary, LazyRouteLoaded } from "./components/LazyRouteBoundary.tsx";
import { SurfaceChunkLoadError, surfaceLoadError } from "./components/RootErrorBoundary.tsx";
import { toastManager } from "./components/ui/toast";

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
  const Deferred = deferredSurface(load, { reloadGuard: "test-fleet" });
  const root = createRoot(node);
  act(() => root.render(<Boundary><Deferred label="fleet" /></Boundary>));
  await flush();
  expect(node.querySelector("[data-boundary]")?.textContent).toContain("Failed to fetch dynamically imported module");
  await expect(Deferred.preload()).resolves.toBeUndefined();
  expect(load).toHaveBeenCalledTimes(2);
  act(() => root.unmount());
});

it("a preloaded surface renders in its first render", async () => {
  const Deferred = deferredSurface(async () => Panel, { reloadGuard: "test-ready" });
  await Deferred.preload();
  const root = createRoot(node);
  act(() => root.render(<Deferred label="ready" />));
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:ready");
  act(() => root.unmount());
});

it("a pending view holds the surface's place until the chunk arrives, with no blank frame in between", async () => {
  let arrive: (panel: typeof Panel) => void = () => {};
  const Deferred = deferredSurface(() => new Promise<typeof Panel>((resolve) => { arrive = resolve; }), {
    pending: ({ label }: { readonly label: string }) => <p data-skeleton="">skeleton:{label}</p>,
    reloadGuard: "test-pending",
  });
  const root = createRoot(node);
  const seen: string[] = [];
  const observer = new MutationObserver(() => { seen.push(node.innerHTML); });
  observer.observe(node, { childList: true, subtree: true, characterData: true });
  act(() => root.render(<Deferred label="bot" />));
  await flush();
  expect(node.querySelector("[data-skeleton]")?.textContent).toBe("skeleton:bot");
  arrive(Panel);
  await flush();
  observer.disconnect();
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:bot");
  expect(node.querySelector("[data-skeleton]")).toBeNull();
  expect(seen.filter((html) => html === "")).toEqual([]);
  act(() => root.unmount());
});

it("an on-demand dialog whose chunk fails raises one error toast; its action retries and the toast closes", async () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast-1" as ReturnType<typeof toastManager.add>);
  const close = vi.spyOn(toastManager, "close").mockImplementation(() => {});
  const load = vi.fn<() => Promise<typeof Panel>>().mockRejectedValueOnce(chunkError()).mockResolvedValueOnce(Panel);
  const Dialog = deferredSurface(load, { failed: DeferredLoadFailedToast });
  const root = createRoot(node);
  act(() => root.render(<Dialog label="snooze" />));
  await flush();
  expect(add).toHaveBeenCalledTimes(1);
  const toast = add.mock.calls[0]![0] as { type: string; actionProps: { onClick: () => void } };
  expect(toast.type).toBe("error");
  expect(node.querySelector("[data-panel]")).toBeNull();

  act(() => toast.actionProps.onClick());
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  expect(close).toHaveBeenCalledWith("toast-1");
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:snooze");
  expect(add).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
});

it("dismissing the failure toast cancels the owner, and a later successful load replaces a failed view", async () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast-2" as ReturnType<typeof toastManager.add>);
  vi.spyOn(toastManager, "close").mockImplementation(() => {});
  const load = vi.fn<() => Promise<typeof Panel>>().mockRejectedValueOnce(chunkError()).mockResolvedValueOnce(Panel);
  const onCancel = vi.fn();
  const Dialog = deferredSurface(load, { failed: ({ retry }) => <DeferredLoadFailedToast retry={retry} onCancel={onCancel} /> });
  const root = createRoot(node);
  act(() => root.render(<Dialog label="update" />));
  await flush();
  const toast = add.mock.calls[0]![0] as { onClose: () => void };
  act(() => toast.onClose());
  expect(onCancel).toHaveBeenCalledTimes(1);

  // The owner opens it again: its open fetches the chunk (preload), and the mounted failed view shows the surface.
  await act(async () => { await Dialog.preload(); });
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  expect(node.querySelector("[data-panel]")?.textContent).toBe("panel:update");
  expect(onCancel).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
});

describe("the route's chunk reload guard (P14-5 Gap 1)", () => {
  const route = "test-route";
  const guardKey = `goat2:chunk-reload:${route}`;
  // The chunk fallback: the catalog text ("This view could not be loaded. ...") or, before the catalog loads, the boundary's own.
  const failedText = /could not be loaded/;
  beforeEach(() => sessionStorage.clear());

  /** Lets React and the rejected loads settle (a few macrotask turns, inside act). */
  async function until(done: () => boolean) {
    for (let turn = 0; turn < 50 && !done(); turn++) {
      // discipline-allow: test-fixed-sleep one macrotask turn per poll of a bounded wait (50 turns), not a fixed wait
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
    }
  }

  /**
   * Page loads: each renders `page` in a fresh root (a real reload evaluates the modules again, so `page` makes its own
   * surfaces) and counts reloads; it loads again after a reload, up to `limit` loads. Returns the reloads and the last
   * page's text.
   */
  async function pageLoads(page: (reload: () => void) => ReactNode, limit = 5): Promise<{ reloads: number; text: string }> {
    let reloads = 0;
    let text = "";
    for (let load = 1; load <= limit; load++) {
      const before = reloads;
      const root = createRoot(node);
      act(() => root.render(page(() => { reloads++; })));
      await until(() => reloads > before || failedText.test(node.textContent ?? ""));
      text = node.textContent ?? "";
      act(() => root.unmount());
      if (reloads === before) break;
    }
    return { reloads, text };
  }

  it("a lazy page that rendered never clears the guard of a surface inside it whose chunk keeps failing", async () => {
    // Settings' shape: the page is React.lazy with its LazyRouteLoaded marker, a section inside it is a deferred surface.
    const { reloads, text } = await pageLoads((reload) => {
      const Section = deferredSurface<object>(() => Promise.reject(chunkError()), { reloadGuard: "test-section" });
      const Page = lazy(async () => ({ default: () => <div><p data-page="">page</p><Section /></div> }));
      return (
        <LazyRouteBoundary route={route} reload={reload}>
          <Suspense fallback={<p>loading</p>}><Page /><LazyRouteLoaded route={route} /></Suspense>
        </LazyRouteBoundary>
      );
    });
    expect(reloads).toBe(1);
    expect(text).toMatch(failedText);
    expect(sessionStorage.getItem(guardKey)).toBe("surface:test-section");
  });

  it("only the surface that owns the guard clears it, once it rendered: not its pending view, another surface or a marker", async () => {
    const Other = deferredSurface(async () => Panel, { reloadGuard: "test-other" });
    await Other.preload();
    const failingChat = (reload: () => void) => {
      const Chat = deferredSurface<object>(() => Promise.reject(chunkError()), { reloadGuard: "test-chat" });
      return <LazyRouteBoundary route={route} reload={reload}><Other label="other" /><Chat /></LazyRouteBoundary>;
    };
    // The chat's chunk fails: one reload, and the guard names the chat surface (the other surface rendered meanwhile).
    expect((await pageLoads(failingChat, 1)).reloads).toBe(1);
    expect(sessionStorage.getItem(guardKey)).toBe("surface:test-chat");

    // The next load: the chat's chunk is slow; its pending view, the other surface and a lazy marker render.
    let arrive: (panel: typeof Panel) => void = () => {};
    const Chat = deferredSurface(() => new Promise<typeof Panel>((resolve) => { arrive = resolve; }), {
      pending: () => <p data-skeleton="">loading</p>,
      reloadGuard: "test-chat",
    });
    const root = createRoot(node);
    act(() => root.render(<LazyRouteBoundary route={route}><Other label="other" /><Chat label="chat" /><LazyRouteLoaded route={route} /></LazyRouteBoundary>));
    await flush();
    expect(node.querySelector("[data-skeleton]")).not.toBeNull();
    expect(sessionStorage.getItem(guardKey)).toBe("surface:test-chat");
    // The chat renders: now its guard clears.
    arrive(Panel);
    await flush();
    expect([...node.querySelectorAll("[data-panel]")].map((panel) => panel.textContent)).toEqual(["panel:other", "panel:chat"]);
    expect(sessionStorage.getItem(guardKey)).toBeNull();
    act(() => root.unmount());

    // A later failure of its chunk reloads the page once again.
    expect((await pageLoads(failingChat, 1)).reloads).toBe(1);
  });

  it("two surfaces of one route whose shared chunk keeps failing reload the page once", async () => {
    const { reloads, text } = await pageLoads((reload) => {
      const load = () => Promise.reject(chunkError());
      const Sidebar = deferredSurface<object>(load, { reloadGuard: "test-sidebar" });
      const Screen = deferredSurface<object>(load, { reloadGuard: "test-screen" });
      return <LazyRouteBoundary route={route} reload={reload}><Sidebar /><Screen /></LazyRouteBoundary>;
    });
    expect(reloads).toBe(1);
    expect(text).toMatch(failedText);
  });

  it("a load error that is not a chunk error keeps its identity and never reloads the page", async () => {
    const chunk = chunkError();
    const tagged = surfaceLoadError("test-tagged", chunk);
    expect(tagged).toBeInstanceOf(SurfaceChunkLoadError);
    expect(tagged).toMatchObject({ name: chunk.name, message: chunk.message, cause: chunk, reloadGuard: "test-tagged" });
    const broken = new Error("the module threw while it evaluated");
    expect(surfaceLoadError("test-tagged", broken)).toBe(broken);

    const { reloads, text } = await pageLoads((reload) => {
      const Broken = deferredSurface<object>(() => Promise.reject(broken), { reloadGuard: "test-broken" });
      return <LazyRouteBoundary route={route} reload={reload}><Broken /></LazyRouteBoundary>;
    });
    expect(reloads).toBe(0);
    expect(text).toContain(broken.message);
    expect(sessionStorage.getItem(guardKey)).toBeNull();
  });
});
