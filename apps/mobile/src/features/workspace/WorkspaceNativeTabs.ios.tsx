import {
  NAVIGATION_TAB_ICONS,
  useEnabledNavigationTabs,
} from "./navigation-tabs";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import { useSafeGT } from "../../i18n/safeGT";
import {
  createElement,
  memo,
  use,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { View, useWindowDimensions, type NativeSyntheticEvent } from "react-native";
import {
  Tabs,
  type TabSelectedEvent,
  type TabSelectionPreventedEvent,
  type TabSelectionRejectedEvent,
} from "react-native-screens";

import { WorkspaceTabsContext, useWorkspaceTabs } from "./WorkspaceTabsContext";
import {
  NATIVE_WORKSPACE_TAB_SLOTS,
  resolveWorkspaceChrome,
  workspaceTabForNativeSlot,
  type WorkspaceTab,
} from "./workspace-tabs-state";
import {
  NativeWorkspaceModeContext,
  NativeWorkspaceTabActivityContext,
  WorkspaceSlotOptionsContext,
} from "../../native/v5-workspace-context";
import { useCompactWorkspaceTabs, useSystemWorkspaceTabBar } from "./useSystemWorkspaceTabBar";
import { RenderErrorBoundary, RenderFailureView } from "../../components/RenderErrorBoundary";
import { useControlTheme } from "../../components/ui/useControlTheme";
import { useDeviceType } from "../../native/native-layout-metrics";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { PaneVisibilityProvider } from "../../lib/paneVisibility";

type SidebarTabsProps = {
  readonly compact?: boolean;
  readonly centered?: boolean;
  readonly reserveComposeSpace?: boolean;
  readonly onNewTask?: (() => void) | undefined;
};
let workspaceSidebarTabsComponent: ComponentType<SidebarTabsProps> | undefined;
function loadWorkspaceSidebarTabs(): ComponentType<SidebarTabsProps> {
  workspaceSidebarTabsComponent ??= (
    require("./WorkspaceSidebarTabs") as {
      readonly WorkspaceSidebarTabs: ComponentType<SidebarTabsProps>;
    }
  ).WorkspaceSidebarTabs;
  return workspaceSidebarTabsComponent;
}

type SlotWorkspace = NonNullable<ReturnType<typeof useWorkspaceTabs>>;
type TabDestination = WorkspaceTab | "settings";
type RenderTab = (workspace: SlotWorkspace, prewarming: boolean) => ReactNode;

const TabRenderSlot = memo(function TabRenderSlot(props: {
  readonly render: RenderTab;
  readonly workspace: SlotWorkspace;
  readonly prewarming: boolean;
}) {
  return <>{props.render(props.workspace, props.prewarming)}</>;
});

/**
 * Retain each native controller tree; removing its root can leave RNS's stack empty. A retained
 * slot that is not on screen keeps its React state, while hooks that read usePaneVisible (atom
 * reads, store reads and clocks) stop updating it; they catch up once when it shows again.
 */
function RetainedWorkspaceTab(props: {
  readonly destination: TabDestination;
  readonly active: boolean;
  readonly presented: boolean;
  readonly immediate: boolean;
  readonly prewarm: boolean;
  readonly ready: boolean;
  readonly identity: string;
  readonly setReady: (identity: string, ready: boolean) => void;
  readonly children: RenderTab;
}) {
  const workspace = useWorkspaceTabs()!;
  const { active, children, destination, identity, immediate, prewarm, ready, setReady } = props;
  const [retained, setRetained] = useState<{
    readonly source: SlotWorkspace;
    readonly workspace: SlotWorkspace;
    readonly children: RenderTab;
    readonly prewarming: boolean;
  } | null>(() =>
    active ? { source: workspace, workspace, children, prewarming: false } : null,
  );
  // Active tabs render the latest workspace/children directly without synchronous render-time
  // setState churn; layout effect snapshots the active tree so switching away retains UIKit stacks.
  // oxlint-disable-next-line goat/react-effect-budget -- captures latest tab content for retention without render-time setState churn
  useLayoutEffect(() => {
    if (active) {
      setRetained((current) =>
        current !== null &&
        !current.prewarming &&
        current.source === workspace &&
        current.children === children
          ? current
          : { source: workspace, workspace, children, prewarming: false },
      );
      return;
    }
    if (prewarm) {
      setRetained((current) => {
        if (
          current !== null &&
          (immediate || !current.prewarming || (current.source === workspace && current.children === children))
        ) {
          return current;
        }
        return {
          source: workspace,
          workspace: {
            ...workspace,
            settingsOpen: destination === "settings",
            state:
              destination === "settings"
                ? workspace.state
                : { ...workspace.state, selectedTab: destination },
          },
          children,
          prewarming: true,
        };
      });
    }
  }, [active, prewarm, workspace, children, destination, immediate]);
  const content = active
    ? { source: workspace, workspace, children, prewarming: false }
    : retained;
  const paneVisible = active || props.presented;
  // Whether this slot is the visible one, read by cleanups after the switch has committed.
  const activeRef = useRef(props.active);
  useLayoutEffect(() => {
    activeRef.current = props.active;
  }, [props.active]);
  const isActive = useCallback(() => activeRef.current, []);
  const activity = useMemo(
    () => ({
      active,
      presented: props.presented,
      prewarming: content?.prewarming === true,
      isActive,
    }),
    [active, props.presented, content?.prewarming, isActive],
  );
  const [optionsByRoute, setOptionsByRoute] = useState<ReadonlyMap<string, object>>(new Map());
  // Stable, so writers and the cleanups that depend on them don't re-run on every write.
  const setRouteOptions = useCallback(
    (routeKey: string, options: object) =>
      setOptionsByRoute((current) =>
        new Map(current).set(routeKey, { ...current.get(routeKey), ...options }),
      ),
    [],
  );
  const slotOptions = useMemo(
    () => ({ byRoute: optionsByRoute, set: setRouteOptions }),
    [optionsByRoute, setRouteOptions],
  );
  // oxlint-disable-next-line goat/react-effect-budget -- keeps the outgoing tab visible for one frame while the incoming tab commits
  useLayoutEffect(() => {
    if (immediate || !active || ready) return;
    const frame = requestAnimationFrame(() => setReady(identity, true));
    return () => cancelAnimationFrame(frame);
  }, [immediate, active, ready, identity, setReady]);

  // oxlint-disable-next-line goat/react-effect-budget -- a removed or reassigned slot must mount again
  useLayoutEffect(() => () => setReady(identity, false), [identity, setReady]);
  // Built inside TabRenderSlot under RenderErrorBoundary so both render-prop and screen throws
  // are contained without aborting the tab switch or blocking `setReady(identity, true)`.
  return content ? (
    <NativeWorkspaceTabActivityContext value={activity}>
      <WorkspaceSlotOptionsContext value={slotOptions}>
        <WorkspaceTabsContext value={content.workspace}>
          <PaneVisibilityProvider visible={paneVisible}>
            <RenderErrorBoundary
              resetKeys={[identity, destination, active]}
              renderFallback={(failureProps) => <RenderFailureView {...failureProps} />}
            >
              <TabRenderSlot
                render={content.children}
                workspace={content.workspace}
                prewarming={content.prewarming}
              />
            </RenderErrorBoundary>
          </PaneVisibilityProvider>
        </WorkspaceTabsContext>
      </WorkspaceSlotOptionsContext>
    </NativeWorkspaceTabActivityContext>
  ) : null;
}

export function WorkspaceNativeTabs(props: {
  readonly children: RenderTab;
  readonly hidden: boolean;
}) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs()!;
  const order = useEnabledNavigationTabs();
  const primaryTabs = order.slice(0, 4);
  const overflow = order[4];
  const selectTab = useSelectWorkspaceTab();
  const [provenance, setProvenance] = useState(0);
  const latestProvenance = useRef(-1);
  const acceptProvenance = (value: number) => {
    if (value < latestProvenance.current) return false;
    latestProvenance.current = value;
    setProvenance(value);
    return true;
  };
  const systemTabBar = useSystemWorkspaceTabBar();
  const nativeWorkspace = use(NativeWorkspaceModeContext);
  const deviceType = useDeviceType();
  const compactTabs = useCompactWorkspaceTabs();
  const { layout, startNewTask } = useAdaptiveWorkspaceLayout();
  const selectedTab = workspace.state.selectedTab;
  const chrome = resolveWorkspaceChrome({
    platform: "ios",
    deviceType,
    layout,
    nativeWorkspace,
    selectedTab,
    settingsOpen: workspace.settingsOpen,
    tabsHidden: props.hidden,
  });
  const compactSidebarTabs = chrome.compactSidebarTabs;
  const centeredJsSplitBar = chrome.centeredJsSplitBar;
  const { width } = useWindowDimensions();
  const { colors } = useControlTheme();
  const selectedSlot = workspace.settingsOpen ? -1 : primaryTabs.indexOf(selectedTab);
  const selectedScreenKey = NATIVE_WORKSPACE_TAB_SLOTS[selectedSlot] ?? "settings";
  const slots = NATIVE_WORKSPACE_TAB_SLOTS.flatMap((slot, index) => {
    const destination = slot === "settings" ? slot : primaryTabs[index];
    if (!destination) return [];
    const tab = destination === "settings" ? (overflow ?? selectedTab) : destination;
    return [{ slot, destination, tab, identity: `${slot}:${destination}` }];
  });
  const [readySlots, setReadySlots] = useState<ReadonlySet<string>>(() => new Set());
  const setReady = useCallback((identity: string, ready: boolean) => {
    setReadySlots((current) => {
      if (current.has(identity) === ready) return current;
      const next = new Set(current);
      if (ready) next.add(identity);
      else next.delete(identity);
      return next;
    });
  }, []);
  const selectedController = slots.find(({ slot }) => slot === selectedScreenKey);
  const [shownController, setShownController] = useState(selectedController);
  // A native slot can be reused by a different destination when a tab is enabled or disabled.
  const retainedController = slots.find(({ identity }) => identity === shownController?.identity);
  const visibleController =
    selectedController && (compactTabs || readySlots.has(selectedController.identity))
      ? selectedController
      : (retainedController ?? selectedController);
  if (visibleController?.identity !== shownController?.identity) {
    setShownController(visibleController);
  }
  const visibleScreenKey = visibleController?.slot ?? selectedScreenKey;
  const request = { selectedScreenKey: visibleScreenKey, baseProvenance: provenance };
  // Compact slots bypass readySlots. Remember visits as well as idle mounts so a
  // tap overtaking the queue never schedules a second mount of the same controller.
  // Lazy initializer avoids a guaranteed synchronous mount-time render retry on iPhone.
  const selectedIdentity = selectedController?.identity;
  const [warmed, setWarmed] = useState<readonly string[]>(() =>
    compactTabs && selectedIdentity ? [selectedIdentity] : [],
  );
  if (compactTabs && selectedIdentity && !warmed.includes(selectedIdentity)) {
    setWarmed([...warmed, selectedIdentity]);
  }
  const next = compactTabs && !props.hidden && !workspace.settingsOpen
    ? slots.find(({ slot, identity }) =>
        slot !== "settings" && slot !== selectedScreenKey && !warmed.includes(identity))?.identity
    : undefined;
  // oxlint-disable-next-line goat/react-effect-budget -- schedule only one passive phone shell per idle turn
  useEffect(() => {
    if (!next) return;
    const idle = requestIdleCallback(() => {
      setWarmed((current) => current.includes(next) ? current : [...current, next]);
    });
    return () => cancelIdleCallback(idle);
  }, [next, selectedIdentity]);
  const [prewarm, setPrewarm] = useState(false);
  const canPrewarm = layout.usesSplitView && readySlots.size > 0;
  // oxlint-disable-next-line goat/react-effect-budget -- prewarms hidden column pages after the visible tab settles
  useEffect(() => {
    if (!canPrewarm || prewarm) return;
    const idle = requestIdleCallback(() => setPrewarm(true), { timeout: 2_000 });
    return () => cancelIdleCallback(idle);
  }, [canPrewarm, prewarm]);
  return (
    <View style={{ flex: 1 }}>
      <Tabs.Host
        navStateRequest={request}
        tabBarHidden={props.hidden || !systemTabBar}
        ios={{
          tabBarControllerMode: "tabBar",
          tabBarMinimizeBehavior: "never",
          tabBarTintColor: colors["--color-primary"],
        }}
        onTabSelectionRejected={({
          nativeEvent,
        }: NativeSyntheticEvent<TabSelectionRejectedEvent>) =>
          acceptProvenance(nativeEvent.provenance)
        }
        onTabSelectionPrevented={({
          nativeEvent,
        }: NativeSyntheticEvent<TabSelectionPreventedEvent>) => {
          if (!acceptProvenance(nativeEvent.provenance)) return;
          const tab = workspaceTabForNativeSlot(primaryTabs, nativeEvent.preventedScreenKey);
          if (tab) selectTab(tab);
        }}
        onTabSelected={({ nativeEvent }: NativeSyntheticEvent<TabSelectedEvent>) => {
          if (!acceptProvenance(nativeEvent.provenance)) return;
          if (nativeEvent.actionOrigin === "programmatic-js") return;
          const tab = workspaceTabForNativeSlot(primaryTabs, nativeEvent.selectedScreenKey);
          if (tab) selectTab(tab);
        }}
      >
        {slots.map(({ slot, destination, tab, identity }) => {
          const settings = destination === "settings";
          const ready = readySlots.has(identity);
          return (
            <Tabs.Screen
              // Stable slot controllers keep UIKit's stacks attached when a section moves into Settings.
              key={slot}
              screenKey={slot}
              preventNativeSelection={!compactTabs && !ready && slot !== visibleScreenKey}
              title=""
              tabBarItemAccessibilityLabel={
                settings ? gt("Settings") : localizedWorkspaceTabLabel(tab, gt)
              }
              ios={{
                icon: settings
                  ? { type: "sfSymbol", name: "gearshape" }
                  : { type: "sfSymbol", name: NAVIGATION_TAB_ICONS[tab] },
                selectedIcon:
                  !settings && tab === "inbox"
                    ? { type: "sfSymbol", name: "tray.fill" }
                    : undefined,
                overrideScrollViewContentInsetAdjustmentBehavior: false,
              }}
            >
              <RetainedWorkspaceTab
                key={identity}
                destination={destination}
                identity={identity}
                active={slot === selectedScreenKey}
                presented={slot === visibleScreenKey}
                immediate={compactTabs}
                prewarm={compactTabs
                  ? !settings && warmed.includes(identity)
                  : prewarm && layout.usesSplitView && destination !== "library" && destination !== "inbox"}
                ready={compactTabs || ready}
                setReady={setReady}
              >
                {props.children}
              </RetainedWorkspaceTab>
            </Tabs.Screen>
          );
        })}
      </Tabs.Host>
      {chrome.showsNativeTabsSidebarBar && !compactTabs ? (
        <View
          pointerEvents="box-none"
          style={
            centeredJsSplitBar
              ? {
                  position: "absolute",
                  left: 0,
                  right: 0,
                  bottom: 0,
                  height: 128,
                }
              : {
                  position: "absolute",
                  left: 0,
                  bottom: 0,
                  width: layout.listPaneWidth ?? width,
                  height: 128,
                }
          }
        >
          {createElement(loadWorkspaceSidebarTabs(), {
            compact: compactSidebarTabs,
            centered: centeredJsSplitBar,
            reserveComposeSpace: centeredJsSplitBar ? false : compactSidebarTabs,
            onNewTask:
              compactSidebarTabs && !workspace.settingsOpen && selectedTab === "threads"
                ? startNewTask
                : undefined,
          })}
        </View>
      ) : null}
    </View>
  );
}
