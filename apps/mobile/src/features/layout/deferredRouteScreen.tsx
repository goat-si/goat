import { createElement, type ComponentType } from "react";

/**
 * A route screen whose module runs when the route first renders instead of at app start.
 * `load` must call require() with a literal path so Metro still resolves and bundles the module.
 */
export function deferredScreen<Props extends object>(
  load: () => ComponentType<Props>,
): ComponentType<Props> {
  let Resolved: ComponentType<Props> | undefined;
  function DeferredRouteScreen(props: Props) {
    Resolved ??= load();
    return createElement(Resolved, props);
  }
  return DeferredRouteScreen;
}
