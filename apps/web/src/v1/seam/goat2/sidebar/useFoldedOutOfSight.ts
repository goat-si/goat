// GOAT 2 seam (PERF-P0-05, lane R4-PERF-IOSURFACE): the launched threads the sidebar list folds out of sight.
import { useContext, useLayoutEffect } from "react";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { SidebarFoldedKeysContext } from "../../../../threads/useSidebarCards.ts";

type Thread = { readonly id: string; readonly environmentId: string };

/**
 * Publishes to the sidebar cards store (SidebarFoldedKeysContext) the store keys of the launched threads in no open group
 * on a drawn path, so their routine frames keep the cards the list has. Search lists folded threads as rows, so while it
 * runs nothing counts as folded. Outside ThreadSidebarCards (no store) it does nothing.
 */
export function usePublishFoldedOutOfSight<T extends Thread>(input: {
  readonly roots: readonly T[];
  readonly childrenByParentKey: ReadonlyMap<string, readonly T[]>;
  readonly isExpanded: (parentKey: string) => boolean;
  readonly shownChildrenOf: (parentKey: string) => readonly T[];
  readonly keyOf: (thread: T) => string;
  readonly machineOf: (key: string) => { readonly nodeId: string } | null | undefined;
  readonly searching: boolean;
}): void {
  const publish = useContext(SidebarFoldedKeysContext);
  let folded = "";
  if (publish !== null && !input.searching && input.childrenByParentKey.size > 0) {
    const drawn = new Set<string>();
    const open = (key: string) => {
      if (!input.isExpanded(key)) return;
      for (const child of input.shownChildrenOf(key)) {
        const childKey = input.keyOf(child);
        if (drawn.has(childKey)) continue;
        drawn.add(childKey);
        open(childKey);
      }
    };
    for (const root of input.roots) open(input.keyOf(root));
    const keys: string[] = [];
    for (const children of input.childrenByParentKey.values()) {
      for (const child of children) {
        const key = input.keyOf(child);
        if (!drawn.has(key)) keys.push(threadKey(child.id, input.machineOf(key)));
      }
    }
    folded = keys.sort().join("\n");
  }
  useLayoutEffect(() => { publish?.(new Set(folded === "" ? [] : folded.split("\n"))); }, [publish, folded]);
  useLayoutEffect(() => () => publish?.(new Set()), [publish]);
}
