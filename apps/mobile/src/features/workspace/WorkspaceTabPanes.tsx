import { Activity, useEffect, useState, type ReactNode } from "react";
import { View } from "react-native";

/**
 * Top-level tabs swap in a single frame. A tab mounts on its first visit and then stays mounted
 * while hidden, so returning to it shows its list as it was left instead of an empty one that
 * fills in. Hidden tabs keep their state but run no effects, so they register no keyboard
 * commands, back handlers, or header options.
 *
 * `prewarm` tabs mount hidden once the app is idle after the first tab settles, so their first
 * visit also shows a ready list. Prewarming is not a visit: the tab stays hidden and runs no
 * effects until it is selected.
 *
 * When `resetKey` changes (e.g. a Light/Dark or palette theme switch on Android), hidden
 * `<Activity>` panes are evicted so they remount with fresh theme styles on next visit rather
 * than surfacing stale colors cached while hidden.
 */
export function WorkspaceTabPanes<Tab extends string>(props: {
  readonly tabs: readonly Tab[];
  readonly selected: Tab;
  readonly resetKey?: string;
  readonly prewarm?: readonly Tab[];
  readonly renderTab: (tab: Tab) => ReactNode;
}) {
  const [state, setState] = useState<{
    readonly resetKey: string | undefined;
    readonly selected: Tab;
    readonly visited: readonly Tab[];
    readonly prewarmed: readonly Tab[];
    readonly generation: number;
  }>(() => ({
    resetKey: props.resetKey,
    selected: props.selected,
    visited: [props.selected],
    prewarmed: [],
    generation: 0,
  }));

  let visited = state.visited;
  let prewarmed = state.prewarmed;
  let generation = state.generation;
  if (state.resetKey !== props.resetKey) {
    visited = [props.selected];
    prewarmed = [];
    generation = state.selected === props.selected ? state.generation : state.generation + 1;
    setState({
      resetKey: props.resetKey,
      selected: props.selected,
      visited,
      prewarmed,
      generation,
    });
  } else if (state.selected !== props.selected) {
    visited = state.visited.includes(props.selected)
      ? state.visited
      : [...state.visited, props.selected];
    setState({
      resetKey: props.resetKey,
      selected: props.selected,
      visited,
      prewarmed,
      generation,
    });
  }

  // A string, so a new array with the same tabs doesn't schedule another pass.
  const prewarmTabs = (props.prewarm ?? []).filter((tab) => props.tabs.includes(tab)).join("\n");
  // oxlint-disable-next-line goat/react-effect-budget -- mounts priority tabs hidden once the visible tab settles
  useEffect(() => {
    if (!prewarmTabs) return;
    const idle = requestIdleCallback(
      () =>
        setState((current) => {
          const missing = (prewarmTabs.split("\n") as Tab[]).filter(
            (tab) => !current.visited.includes(tab) && !current.prewarmed.includes(tab),
          );
          return missing.length === 0
            ? current
            : { ...current, prewarmed: [...current.prewarmed, ...missing] };
        }),
      { timeout: 2_000 },
    );
    return () => cancelIdleCallback(idle);
  }, [prewarmTabs, state.resetKey]);

  return props.tabs.map((tab) =>
    visited.includes(tab) || prewarmed.includes(tab) ? (
      <Activity
        key={generation === 0 ? tab : `${tab}:${generation}`}
        mode={tab === props.selected ? "visible" : "hidden"}
      >
        <View className="flex-1">{props.renderTab(tab)}</View>
      </Activity>
    ) : null,
  );
}
