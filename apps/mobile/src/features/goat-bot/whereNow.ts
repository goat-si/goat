import type { NavigationProp, ParamListBase, useNavigation } from "@react-navigation/native";

type Navigation = Omit<NavigationProp<ParamListBase>, "getParent"> & {
  getParent: () => Navigation | undefined;
};
type Route = { readonly key: string; readonly params?: object; readonly state?: State };
type State = { readonly index?: number; readonly routes: ReadonlyArray<Route> };

/**
 * The focused route at every level, with its params. A create that answers later opens its bot only
 * if this still reads as it did at the tap.
 */
export function whereNow(navigation: ReturnType<typeof useNavigation>): string {
  let root = navigation as unknown as Navigation;
  for (let parent = root.getParent(); parent !== undefined; parent = parent.getParent())
    root = parent;
  const focused: Array<[string, object | null]> = [];
  let state: State | undefined = root.getState() as State;
  while (state !== undefined) {
    const route: Route | undefined = state.routes[state.index ?? 0];
    if (route === undefined) break;
    focused.push([route.key, route.params ?? null]);
    state = route.state;
  }
  return JSON.stringify(focused);
}
