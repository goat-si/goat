import { createContext, use, type Dispatch } from "react";

import type {
  WorkspaceSearchTab,
  WorkspaceTabsAction,
  WorkspaceTabsState,
} from "./workspace-tabs-state";

/**
 * The workspace tabs context on its own: hooks that only read it (composers, bot screens) import
 * this module, so they do not load the provider's preference and runtime state with it.
 */
export const WorkspaceTabsContext = createContext<{
  readonly state: WorkspaceTabsState;
  readonly dispatch: Dispatch<WorkspaceTabsAction>;
  readonly isTabActive: (tab: WorkspaceSearchTab) => boolean;
  readonly bottomClearance: number;
  /** The window's bottom safe area, which the workspace zeroes for content under floating tabs. */
  readonly bottomSafeArea?: number;
  /** Whether this workspace root renders the floating Muse dock (iPhone) vs docked/sidebar tabs (iPad/Duo). */
  readonly usesFloatingDock?: boolean;
  readonly settingsOpen: boolean;
  readonly getScrollOffset: (tab: WorkspaceSearchTab) => number;
  readonly recordScrollOffset: (tab: WorkspaceSearchTab, offset: number) => void;
} | null>(null);

export function useWorkspaceTabs() {
  return use(WorkspaceTabsContext);
}
