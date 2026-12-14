import { resolveSelectedNavigationTab } from "./navigation-tab-order";
import { useNavigationTabOrder, useHiddenNavigationTabs } from "./navigation-tabs";
import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  type ReactNode,
} from "react";
import {
  initialWorkspaceTabsState,
  workspaceTabsReducer,
  type WorkspaceSearchTab,
  type WorkspaceTab,
} from "./workspace-tabs-state";
import { WorkspaceTabsContext } from "./workspace-tabs-context";
import { afterNextPaint } from "../../perf/perfClock";
import { isPerfTracingEnabled, markNavPainted } from "../../perf/perfTrace";

export { WorkspaceTabsContext, useWorkspaceTabs } from "./workspace-tabs-context";

export function WorkspaceTabsProvider(props: {
  readonly children: ReactNode;
  readonly settingsOpen?: boolean;
  readonly initialTab?: WorkspaceTab;
}) {
  const [state, dispatch] = useReducer(
    workspaceTabsReducer,
    props.initialTab,
    initialWorkspaceTabsState,
  );
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  const selected = resolveSelectedNavigationTab(order, hidden, state.selectedTab);
  if (selected && selected !== state.selectedTab) dispatch({ type: "select", tab: selected });
  const activeTab = useRef(state.selectedTab);
  const markedRevision = useRef(state.selectionRevision);
  useLayoutEffect(() => {
    activeTab.current = state.selectedTab;
    const revision = state.selectionRevision;
    if (markedRevision.current === revision) return;
    markedRevision.current = revision;
    if (!isPerfTracingEnabled()) return;
    afterNextPaint(() => {
      if (markedRevision.current === revision) markNavPainted("NAV-01");
    });
  }, [state.selectedTab, state.selectionRevision]);
  const isTabActive = useCallback((tab: WorkspaceSearchTab) => activeTab.current === tab, []);
  const scrollOffsets = useRef<Record<WorkspaceSearchTab, number>>({
    bots: 0,
    threads: 0,
    inbox: 0,
    library: 0,
    pullRequests: 0,
    settings: 0,
  });
  const getScrollOffset = useCallback((tab: WorkspaceSearchTab) => scrollOffsets.current[tab], []);
  const recordScrollOffset = useCallback((tab: WorkspaceSearchTab, offset: number) => {
    scrollOffsets.current[tab] = offset;
  }, []);
  const context = useMemo(
    () => ({
      state,
      dispatch,
      isTabActive,
      bottomClearance: 0,
      settingsOpen: props.settingsOpen ?? false,
      getScrollOffset,
      recordScrollOffset,
    }),
    [state, isTabActive, getScrollOffset, recordScrollOffset, props.settingsOpen],
  );
  return <WorkspaceTabsContext value={context}>{props.children}</WorkspaceTabsContext>;
}
