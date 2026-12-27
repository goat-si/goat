import { useState } from "react";

/** What of a workflow card is open. A choice of the person wins over what the run's state suggests. */
export interface WorkflowDisclosure {
  readonly isOpen: (key: string, suggested: boolean) => boolean;
  /** `open` is what the person sees now. */
  readonly toggle: (key: string, open: boolean) => void;
}

const chosen = (key: string, open: boolean): string => `${key}|${open ? "open" : "closed"}`;

/**
 * `kept` outlives the row: the virtual list drops rows that scroll away, and a card comes back as it was left.
 * `onToggle` lets the timeline hold its place while the row's height changes.
 */
export function useWorkflowDisclosure(kept: Set<string>, onToggle?: (collapsed: boolean) => void): WorkflowDisclosure {
  // The choices made since the row was drawn, as a new map each time: React Compiler does not see a change inside `kept`.
  const [choices, setChoices] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  return {
    isOpen: (key, suggested) => choices.get(key) ?? (kept.has(chosen(key, true)) ? true : kept.has(chosen(key, false)) ? false : suggested),
    toggle: (key, open) => {
      kept.delete(chosen(key, open));
      kept.add(chosen(key, !open));
      onToggle?.(open);
      setChoices((before) => new Map(before).set(key, !open));
    },
  };
}
