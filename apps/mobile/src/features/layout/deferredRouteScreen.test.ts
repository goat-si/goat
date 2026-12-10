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

  it("keeps rendering the same component type, so React never remounts the screen", () => {
    const Screen = deferredScreen(() => LoadedScreen) as FunctionComponent<RouteProps>;
    const props = { route: { key: "thread-1" } };
    const first = Screen(props) as ReactElement<RouteProps>;
    const second = Screen(props) as ReactElement<RouteProps>;
    expect(second.type).toBe(first.type);
  });
});
