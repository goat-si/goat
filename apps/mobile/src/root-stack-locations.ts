import type { NavigationState } from "@react-navigation/native";

/**
 * Computes both the full stack pathname and the underlying workspace location while avoiding a
 * redundant second getPathFromState traversal when no overlay routes are presented.
 */
export function resolveRootStackLocations(
  state: NavigationState,
  getPath: (target: NavigationState) => string,
  isOverlay: (routeName: string) => boolean,
): {
  readonly pathname: string;
  readonly workspacePathname: string;
  readonly workspaceRouteKey: string | undefined;
} {
  const rawPath = getPath(state);
  const pathname = rawPath.startsWith("/") ? rawPath : `/${rawPath}`;
  const nonOverlayRoutes = state.routes.filter((route) => !isOverlay(route.name));
  if (nonOverlayRoutes.length === 0 || nonOverlayRoutes.length === state.routes.length) {
    return {
      pathname,
      workspacePathname: pathname,
      workspaceRouteKey: state.routes[state.index]?.key,
    };
  }
  const effectiveState = {
    ...state,
    routes: nonOverlayRoutes,
    index: nonOverlayRoutes.length - 1,
  } as NavigationState;
  const rawWorkspacePath = getPath(effectiveState);
  return {
    pathname,
    workspacePathname: rawWorkspacePath.startsWith("/") ? rawWorkspacePath : `/${rawWorkspacePath}`,
    workspaceRouteKey: effectiveState.routes[effectiveState.index]?.key,
  };
}
