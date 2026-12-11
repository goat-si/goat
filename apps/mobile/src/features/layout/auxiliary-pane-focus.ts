import { useState } from "react";

import type { WorkspaceAuxiliaryPaneRole } from "../../lib/layout";

/** Which side pane the workspace shows when the route alone would pick another one. */
export interface AuxiliaryPaneFocus {
  readonly role: WorkspaceAuxiliaryPaneRole;
  /** Set by a focused screen, which releases it on blur; otherwise shown once by a command or sheet. */
  readonly owned: boolean;
  /** Whether the layout had a split view when the role was set. */
  readonly usesSplitView: boolean;
}

/**
 * Folding a Z Fold to its cover display, or opening it again, swaps the split view for a single
 * column or back. A role shown once belongs to the pane layout it was shown in, so it is dropped
 * and the route picks the pane again; a screen-owned role stays until that screen releases it.
 */
export function auxiliaryPaneFocusAfterLayout(
  focus: AuxiliaryPaneFocus | null,
  usesSplitView: boolean,
): AuxiliaryPaneFocus | null {
  if (focus === null || focus.owned || focus.usesSplitView === usesSplitView) return focus;
  return null;
}

/** Focus after a command or sheet shows `role`; a screen that already owns that role keeps it. */
export function showAuxiliaryPaneFocus(
  focus: AuxiliaryPaneFocus | null,
  role: WorkspaceAuxiliaryPaneRole,
  usesSplitView: boolean,
): AuxiliaryPaneFocus {
  if (focus?.owned && focus.role === role) return focus;
  return { role, owned: false, usesSplitView };
}

/** The workspace's side-pane focus, dropped as described in `auxiliaryPaneFocusAfterLayout`. */
export function useAuxiliaryPaneFocus(usesSplitView: boolean) {
  const [focus, setFocus] = useState<AuxiliaryPaneFocus | null>(null);
  const settled = auxiliaryPaneFocusAfterLayout(focus, usesSplitView);
  if (settled !== focus) setFocus(settled);
  const focusAuxiliaryPane = (role: WorkspaceAuxiliaryPaneRole | null, owned: boolean) =>
    setFocus((current) =>
      role === null
        ? null
        : owned
          ? { role, owned, usesSplitView }
          : showAuxiliaryPaneFocus(current, role, usesSplitView),
    );
  return { focusedAuxiliaryPaneRole: settled?.role ?? null, focusAuxiliaryPane };
}
