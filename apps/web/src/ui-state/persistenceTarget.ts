import type { PersistenceChoice } from "../providers/PersistenceToggle.tsx";

// The pane owns the action even when its composer has no visible toggle.
type Target = { pane: HTMLElement; scope: string; choice: PersistenceChoice };
const targets = new WeakMap<Element, Target>();

function bindPersistenceTarget(scope: string, choice: PersistenceChoice | undefined) {
  return (pane: HTMLElement | null) => {
    if (!pane || !choice?.supported || choice.disabled) return;
    targets.set(pane, { pane, scope, choice });
    return () => { targets.delete(pane); };
  };
}

/** Never fall back to a different pane if the focused thread cannot change modes. */
function persistenceTarget(opener: Element | null | undefined): Target | null {
  const pane = opener?.closest("[data-thread-main]");
  if (!pane?.isConnected || pane.closest("[hidden]")) return null;
  return targets.get(pane) ?? null;
}

// The keyboard handler loads with the shell. Only a mounted thread registers an action.
export const persistenceActions = { bind: bindPersistenceTarget, get: persistenceTarget };
