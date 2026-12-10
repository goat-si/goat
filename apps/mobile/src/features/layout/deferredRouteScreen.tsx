import { createElement, type ComponentType } from "react";

/**
 * A route screen whose module runs when the route first renders instead of at app start.
 * `load` must call require() with a literal path so Metro still resolves and bundles the module.
 */
export function deferredScreen<Props extends object>(
  load: () => ComponentType<Props>,
): ComponentType<Props> {
  function DeferredRouteScreen(props: Props) {
    return createElement(load(), props);
  }
  return DeferredRouteScreen;
}
