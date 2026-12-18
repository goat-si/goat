import { Activity, useEffect, useState, type ReactNode } from "react";
import { View } from "react-native";

import { PaneVisibilityProvider } from "../../lib/paneVisibility";

/**
 * Top-level tabs swap in a single frame. A tab mounts on its first visit and then stays mounted
 * while hidden, so returning to it shows its list as it was left instead of an empty one that
 * fills in. Hidden tabs keep their state but run no effects, so they register no keyboard
 * commands, back handlers, or header options, and hooks that read usePaneVisible see them hidden.
 *
 * `prewarm` tabs mount hidden, one per idle period after the first tab settles, so their first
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

  // One tab per idle period, so mounting two lists never lands in one long commit.
  const nextPrewarm = props.prewarm?.find(
    (tab) => props.tabs.includes(tab) && !visited.includes(tab) && !prewarmed.includes(tab),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- mounts priority tabs hidden once the visible tab settles
  useEffect(() => {
    if (nextPrewarm === undefined) return;
    const idle = requestIdleCallback(
      () =>
        setState((current) =>
          current.visited.includes(nextPrewarm) || current.prewarmed.includes(nextPrewarm)
            ? current
            : { ...current, prewarmed: [...current.prewarmed, nextPrewarm] },
        ),
      { timeout: 2_000 },
    );
    return () => cancelIdleCallback(idle);
  }, [nextPrewarm]);

  return props.tabs.map((tab) =>
    visited.includes(tab) || prewarmed.includes(tab) ? (
      // The pane marker sits outside Activity: a hidden Activity runs no effects, and the marker's
      // effects are what tell the pane it is hidden.
      <PaneVisibilityProvider
        key={generation === 0 ? tab : `${tab}:${generation}`}
        visible={tab === props.selected}
      >
        <Activity mode={tab === props.selected ? "visible" : "hidden"}>
          <View className="flex-1">{props.renderTab(tab)}</View>
        </Activity>
      </PaneVisibilityProvider>
    ) : null,
  );
}
