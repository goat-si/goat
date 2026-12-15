import type { NavigationState } from "@react-navigation/native";
import { resolveSelectedNavigationTab } from "./navigation-tab-order";
import { useNavigationTabOrder, useHiddenNavigationTabs } from "./navigation-tabs";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  initialWorkspaceTabsState,
  workspaceTabsReducer,
  type WorkspaceSearchTab,
  type WorkspaceTab,
} from "./workspace-tabs-state";
import { WorkspaceTabsContext } from "./workspace-tabs-context";
import {
  clearCommittedDetailPrep,
  consumeCommittedDetailPrep,
  detailLinkIntentSnapshot,
  initialWorkspaceTabForState,
  runRegisteredWorkspaceDetailPreloader,
  subscribeDetailLinkIntent,
  syncedWorkspaceDetailForState,
} from "./workspace-detail-selection";
import { afterNextPaint } from "../../perf/perfClock";
import { isPerfTracingEnabled, markNavPainted } from "../../perf/perfTrace";

export { WorkspaceTabsContext, useWorkspaceTabs } from "./workspace-tabs-context";

export function WorkspaceTabsProvider(props: {
  readonly children: ReactNode;
  readonly settingsOpen?: boolean;
  readonly initialTab?: WorkspaceTab;
  readonly navigationState?: Pick<NavigationState, "index" | "routes">;
  readonly isOverlayRoute?: (route: NavigationState["routes"][number]) => boolean;
}) {
  const syncedDetail =
    props.navigationState !== undefined && typeof syncedWorkspaceDetailForState === "function"
      ? syncedWorkspaceDetailForState(props.navigationState, props.isOverlayRoute)
      : null;
  const resolvedInitialTab =
    props.initialTab ??
    (props.navigationState !== undefined && typeof initialWorkspaceTabForState === "function"
      ? initialWorkspaceTabForState(props.navigationState, props.isOverlayRoute)
      : undefined);
  const [state, dispatch] = useReducer(
    workspaceTabsReducer,
    resolvedInitialTab,
    initialWorkspaceTabsState,
  );
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  const linkIntent = useSyncExternalStore(
    typeof subscribeDetailLinkIntent === "function" ? subscribeDetailLinkIntent : () => () => {},
    typeof detailLinkIntentSnapshot === "function" ? detailLinkIntentSnapshot : () => null,
    typeof detailLinkIntentSnapshot === "function" ? detailLinkIntentSnapshot : () => null,
  );
  const [lastSyncedToken, setLastSyncedToken] = useState<string | null>(
    () => syncedDetail?.token ?? null,
  );
  const [lastLinkSeq, setLastLinkSeq] = useState<number>(() => linkIntent?.seq ?? 0);

  let targetTab = state.selectedTab;
  if (syncedDetail === null && lastSyncedToken !== null) {
    setLastSyncedToken(null);
  } else if (syncedDetail !== null && syncedDetail.token !== lastSyncedToken) {
    setLastSyncedToken(syncedDetail.token);
    const resolved = resolveSelectedNavigationTab(order, hidden, syncedDetail.tab);
    if (resolved === syncedDetail.tab) targetTab = resolved;
  }
  if (linkIntent !== null && linkIntent.seq !== lastLinkSeq) {
    setLastLinkSeq(linkIntent.seq);
    const resolved = resolveSelectedNavigationTab(order, hidden, linkIntent.tab);
    if (resolved === linkIntent.tab) targetTab = resolved;
  }
  const selected = resolveSelectedNavigationTab(order, hidden, targetTab);
  if (selected && selected !== state.selectedTab) dispatch({ type: "select", tab: selected });

  const preparedTokenRef = useRef<string | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Prepare cold/warm deep-linked conversations once without duplicating committed tap preps or re-preparing inspector-only updates.
  useEffect(() => {
    if (syncedDetail === null) {
      preparedTokenRef.current = null;
      if (typeof clearCommittedDetailPrep === "function") clearCommittedDetailPrep();
      return;
    }
    if (preparedTokenRef.current === syncedDetail.prepToken) return;
    preparedTokenRef.current = syncedDetail.prepToken;
    if (
      typeof consumeCommittedDetailPrep === "function" &&
      consumeCommittedDetailPrep(syncedDetail.prepKey)
    ) {
      return;
    }
    if (typeof runRegisteredWorkspaceDetailPreloader === "function") {
      runRegisteredWorkspaceDetailPreloader(syncedDetail.detail);
    }
  }, [syncedDetail]);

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
