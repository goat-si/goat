// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { GoatBotRouteScreen, holdRoutePreloads, UsageRouteScreen } from "../../deferred-route-screens";

// Replace only Metro's literal require. The registration and React mount path are real.
const load = vi.hoisted(() =>
  vi.fn((): ((props: Record<string, unknown>) => ReactNode) => () => <div>Page data</div>),
);
vi.mock("./deferredRouteScreen", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./deferredRouteScreen")>();
  return { deferredScreen: () => actual.deferredScreen(load) };
});

vi.mock("react-native", () => ({
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) =>
    <div data-testid={testID}>{children}</div>,
}));

it("commits a detail shell before evaluating the module and cancels on a fast pop", () => {
  load.mockClear();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const frames = new Map<number, FrameRequestCallback>();
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++id, cb);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (key: number) => frames.delete(key));
  const flush = () => act(() => {
    const jobs = [...frames.values()];
    frames.clear();
    jobs.forEach((cb) => cb(0));
  });

  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() => root.render(<UsageRouteScreen />));
    expect(load).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="transition-rows"]')).not.toBeNull();
    act(() => root.render(null));
    expect(frames.size).toBe(0);
    act(() => root.render(<UsageRouteScreen />));
    flush();
    flush();
    expect(load).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("Page data");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("mounts the Bot route on the first commit without waiting for animation frames", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const frame = vi.fn();
  vi.stubGlobal("requestAnimationFrame", frame);
  let botProps: Record<string, unknown> | null = null;
  load.mockImplementationOnce(() => (props: Record<string, unknown>) => {
    botProps = props;
    return <div>Page data</div>;
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() => root.render(<GoatBotRouteScreen route={{ params: {} }} />));
    expect(host.textContent).toBe("Page data");
    expect(frame).not.toHaveBeenCalled();
    // The chat parks the app's own idle route warmups while its history arrives.
    expect(botProps).toMatchObject({ holdRouteWarmups: holdRoutePreloads });
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
