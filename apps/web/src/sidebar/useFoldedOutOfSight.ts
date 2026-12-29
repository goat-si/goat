import { useContext, useLayoutEffect } from "react";
import { threadKey } from "../host/threadIdentity.ts";
import { SidebarFoldedKeysContext } from "../threads/useSidebarCards.ts";

type Thread = { readonly id: string; readonly environmentId: string };

/** Routine updates can reuse cards hidden by collapsed groups.
 * Search exposes those threads as rows, so it must clear the folded set. */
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
