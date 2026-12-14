import type { FunctionComponent, ReactElement } from "react";
import { describe, expect, it, vi } from "vite-plus/test";

import { deferredScreen } from "./deferredRouteScreen";

interface RouteProps {
  readonly route: { readonly key: string; readonly params?: { readonly id: string } };
}

function LoadedScreen(_props: RouteProps) {
  return null;
}

describe("deferredScreen", () => {
  it("loads the screen module when the route renders, not when it is declared", () => {
    const load = vi.fn(() => LoadedScreen);
    const Screen = deferredScreen(load) as FunctionComponent<RouteProps>;
    expect(load).not.toHaveBeenCalled();

    const props = { route: { key: "thread-1", params: { id: "t1" } } };
    const element = Screen(props) as ReactElement<RouteProps>;

    expect(load).toHaveBeenCalledTimes(1);
    expect(element.type).toBe(LoadedScreen);
    expect(element.props).toEqual(props);
  });

  it("keeps rendering the same component type and caches load() after first resolution", () => {
    const load = vi.fn(() => LoadedScreen);
    const Screen = deferredScreen(load) as FunctionComponent<RouteProps>;
    const props = { route: { key: "thread-1" } };
    const first = Screen(props) as ReactElement<RouteProps>;
    const second = Screen(props) as ReactElement<RouteProps>;
    expect(second.type).toBe(first.type);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("retries load() on a subsequent render if the first evaluation threw", () => {
    let attempts = 0;
    const load = vi.fn(() => {
      attempts += 1;
      if (attempts === 1) throw new Error("transient load failure");
      return LoadedScreen;
    });
    const Screen = deferredScreen(load) as FunctionComponent<RouteProps>;
    const props = { route: { key: "thread-1" } };
    expect(() => Screen(props)).toThrow("transient load failure");
    const recovered = Screen(props) as ReactElement<RouteProps>;
    expect(recovered.type).toBe(LoadedScreen);
    expect(load).toHaveBeenCalledTimes(2);
  });
});
