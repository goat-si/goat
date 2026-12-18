import { TransitionRows } from "../../components/ui/TransitionRows";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { PullRequestLabels } from "./PullRequestLabels";
import { Toolbar } from "../../components/ui/Toolbar";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { restorePullRequestTabScroll } from "./pullRequestTabScroll";
import { guideFocusedRows, type GuideDiffFocus } from "./guide/guideDiffFocus";
import { PullRequestGuideContent } from "./guide/PullRequestGuideScreen";
import { useReviewGuidesEnabled } from "./guide/useReviewGuide";
import { parsePullRequestAnchor } from "@goat2/shared/pullRequestAnchor";
import { usePullRequestActivityFilter } from "./usePullRequestActivityFilter";
import * as Link from "./pullRequestLinkNavigation";
import { usePullRequestLinkReveal } from "./usePullRequestLinkReveal";
import { PullRequestActivityFilters } from "./PullRequestActivityFilters";
import type { LegendListRef } from "@legendapp/list/react-native";
import { AnimatedLegendList } from "@legendapp/list/reanimated";
import Animated from "react-native-reanimated";
import {
  PR_ROW_LAYOUT,
  PR_ROW_ENTER,
  PR_ROW_EXIT,
  PR_POSITION_LAYOUT,
} from "./pullRequestAnimations";
import {
  canPerformPullRequestAction,
  openOnProviderLabel,
  PR_ACTION_ICONS,
  pullRequestActionLabel,
  pullRequestStateAction,
} from "./pullRequestActions";
import * as Clipboard from "expo-clipboard";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { IconButton } from "../../components/ui/IconButton";
import { Button } from "../../components/ui/Button";
import { usePullRequestReviewDraft } from "./usePullRequestReviewDraft";
import { usePullRequestFilesViewed } from "./usePullRequestFilesViewed";
import { usePullRequestPermissions } from "./usePullRequestPermissions";
import { usePullRequestDescription } from "./usePullRequestDescription";
import { usePullRequestAction } from "./usePullRequestAction";
import { annotatePullRequestDiff, reviewPosition } from "./pullRequestDiffComments";
import { usePullRequestFileFilter } from "./usePullRequestFileFilter";
import {
  handlePullRequestDiffDebugEvent,
  pullRequestDiffInitialPosition,
} from "./pullRequestDiffDebug";
import { usePullRequestDiffHighlightFiles } from "./usePullRequestDiffHighlightFiles";
import { isPullRequestTestFile } from "./pullRequestFileFilters";
import { useFocusEffect, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import type { NativeStackNavigationProp } from "@react-navigation/native-stack";
import { RegistryContext, useAtomRefresh } from "@effect/atom-react";
import { pullRequestReviewKey, reviewDraftReplacement } from "./pullRequestReviewDrafts";
import { type PullRequestDetail } from "@goat2/contracts";
import { PullRequestOverviewLoading } from "./PullRequestOverviewLoading";
import { copyPullRequestLink, sharePullRequestLink } from "./pullRequestLink";
import { PullRequestIdentity } from "./PullRequestIdentity";
import { use, useDeferredValue, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Platform, RefreshControl, StyleSheet, View } from "react-native";
import { PullRequestTabScrollView } from "./PullRequestTabScrollView";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { AndroidScreenHeader } from "../../components/ui/AndroidScreenHeader";
import { usePullRequestToolbarHeight } from "./usePullRequestToolbarHeight";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { AndroidWorkspaceSidebarButton } from "../layout/workspace-sidebar-toolbar";
import { useWorkspaceSidebarHeaderItem } from "../layout/useWorkspaceSidebarHeaderItem";
import { useAndroidWorkspaceBack } from "../workspace/useAndroidWorkspaceNavigation";
import { EmptyState } from "../../components/ui/EmptyState";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { usePullRequestConnected } from "./usePullRequestConnected";
import { usePullRequestLiveChecks } from "./usePullRequestLiveChecks";
import { PullRequestReactions } from "./PullRequestReactions";
import { composerPullRequests } from "../../state/pull-requests";
import { useEnvironmentQuery } from "../../state/query";
import { usePullToRefresh } from "../../state/use-pull-to-refresh";
import {
  resolveNativeReviewDiffView,
  type NativeReviewDiffViewHandle,
  type NativeReviewDiffViewProps,
} from "../diffs/nativeReviewDiffSurface";
import {
  getCachedNativeReviewDiffData,
  NATIVE_REVIEW_DIFF_CONTENT_WIDTH,
} from "../review/nativeReviewDiffAdapter";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useAppearanceCodeSurface } from "../settings/appearance/useAppearanceCodeSurface";
import { useNativeReviewDiffBridge } from "../review/useNativeReviewDiffBridge";
import { usePullRequestActivityRows } from "./usePullRequestActivityRows";
import { PullRequestActionToolbar, PullRequestCardGroup } from "./PullRequestControls";
import {
  pullRequestParams,
  pullRequestTarget as requestTarget,
  usePullRequestDiff,
  usePullRequestDiffEntry,
  type PullRequestDiffParams,
  type PullRequestParams,
} from "./usePullRequestDiff";
import { PullRequestReadStatus } from "./PullRequestPresentation";
import { useQueryGenerations, queryGeneration } from "../../persistence/pairedDisplayCache";
import { queryDenied } from "../../persistence/queryDenied";
import { useSafeGT } from "../../i18n/safeGT";
import { usePullRequestFilesSection } from "./PullRequestFiles";
import { usePullRequestMaintainerEdits } from "./usePullRequestMaintainerEdits";
import { PullRequestDescription } from "./PullRequestDescription";
import { PullRequestMediaVisibleContext } from "./PullRequestMedia";
import { PullRequestMarkdownRepository } from "./PullRequestMarkdown";
import {
  PullRequestChecksRow,
  PullRequestBranchRow,
  PullRequestReviewersRow,
} from "./PullRequestStatusRows";
import { PullRequestMergeControls } from "./PullRequestMergeControls";
import { PullRequestStackCard } from "./PullRequestStackCard";
import { usePullRequestStack, type PullRequestStackState } from "./usePullRequestStack";
import { usePullRequestEnvironmentFallback } from "./usePullRequestEnvironmentFallback";
import { capitalizeTerm, sourceControlClients } from "@goat2/client-runtime/source-control-clients";

const EMPTY_IDS: readonly string[] = [];
const NO_TAB_ROWS: ReadonlyArray<{ readonly key: string; readonly content: ReactNode }> = [];

function PullRequestOverview(props: {
  readonly pr: PullRequestDetail;
  readonly description: ReturnType<typeof usePullRequestDescription>;
  readonly params: PullRequestParams;
  readonly stack: PullRequestStackState;
  readonly onDescriptionLayout: (y: number) => void;
  readonly onDescriptionCollapse: () => void;
  readonly descriptionExpanded: boolean;
  readonly onDescriptionExpandedChange: (expanded: boolean) => void;
}) {
  const { pr } = props;
  return (
    <View className="gap-5">
      <PullRequestStackCard params={props.params} state={props.stack} />
      <PullRequestCardGroup>
        <PullRequestChecksRow pr={pr} params={props.params} />
        <PullRequestReviewersRow pr={pr} params={props.params} />
        <Animated.View layout={PR_ROW_LAYOUT}>
          <PullRequestBranchRow pr={pr} params={props.params} />
        </Animated.View>
        <Animated.View layout={PR_ROW_LAYOUT}>
          <PullRequestMergeControls pr={pr} params={props.params} stack={props.stack} />
        </Animated.View>
      </PullRequestCardGroup>
      <PullRequestLabels pr={pr} params={props.params} />
      <Animated.View
        layout={PR_POSITION_LAYOUT}
        onLayout={(event) => props.onDescriptionLayout(event.nativeEvent.layout.y)}
      >
        <PullRequestDescription
          markdown={props.description.body}
          onTaskListChange={props.description.toggleTask}
          onCollapse={props.onDescriptionCollapse}
          expanded={props.descriptionExpanded}
          onExpandedChange={props.onDescriptionExpandedChange}
          footer={<PullRequestReactions params={props.params} />}
        />
      </Animated.View>
    </View>
  );
}

export function PullRequestRouteScreen({ route }: StaticScreenProps<PullRequestParams>) {
  const generation = useQueryGenerations([route.params.environmentId]);
  const returnToList = useAndroidWorkspaceBack();
  const ready = useDeferredValue(true, false);
  return ready ? (
    <PullRequestForOwner key={generation} route={route} returnToList={returnToList} />
  ) : (
    <View className="flex-1 bg-screen">
      <NativeStackScreenOptions options={{ title: `#${route.params.number}` }} />
      <TransitionRows insetTop />
    </View>
  );
}

function PullRequestForOwner({ route, returnToList }: StaticScreenProps<PullRequestParams> & {
  readonly returnToList: ReturnType<typeof useAndroidWorkspaceBack>;
}) {
  const gt = useSafeGT();
  const { layout } = useAdaptiveWorkspaceLayout();
  const sidebarHeaderItem = useWorkspaceSidebarHeaderItem();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const [toolbarHeight, setToolbarHeight] = usePullRequestToolbarHeight(insets.bottom);
  const barInsets = Platform.OS === "ios" ? insets : { top: 0, bottom: 0 };
  // A link's query lands on this route; only the pull request's own fields go further.
  const params = useMemo(() => pullRequestParams(route.params), [route.params]);
  usePullRequestEnvironmentFallback(params);
  const connected = usePullRequestConnected(params.environmentId);
  const [section, setSection] = useState(() => Link.linkedPullRequestSection(params.navigationUrl));
  const requestedSection = useRef(section);
  const [listAnimationsReady, setListAnimationsReady] = useState(false);
  const [descriptionExpanded, setDescriptionExpanded] = useState(false);
  const filesContent = usePullRequestFilesSection(params);
  const guidesEnabled = useReviewGuidesEnabled(params);
  const activityFilterState = usePullRequestActivityFilter(
    parsePullRequestAnchor(params.navigationUrl)?.kind,
  );
  const activityFilter = activityFilterState.filter;
  const activityContent = usePullRequestActivityRows(params, activityFilter);
  const scrollOffsets = useRef<Record<string, number>>({});
  const currentScrollOffset = useRef(-barInsets.top);
  const bodyY = useRef(0);
  const [headerHeight, setHeaderHeight] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);
  const scrollViews = useRef<Partial<Record<typeof section, LegendListRef | null>>>({});
  // Stable refs prevent AnimatedLegendList from reattaching in a render loop.
  const [listRefs] = useState(() => {
    const listRef = (tab: typeof section) => (list: LegendListRef | null) => {
      scrollViews.current[tab] = list;
    };
    return {
      overview: listRef("overview"),
      guide: listRef("guide"),
      activity: listRef("activity"),
    };
  });
  const selectSection = (next: typeof section) => {
    if (next === section) return;
    scrollOffsets.current[section] = currentScrollOffset.current;
    requestedSection.current = next;
    const offset = restorePullRequestTabScroll(scrollViews.current[next], {
      current: currentScrollOffset.current,
      saved: scrollOffsets.current[next],
      bodyY: bodyY.current,
      topInset: insets.top,
      platform: Platform.OS,
    });
    scrollOffsets.current[next] = offset;
    currentScrollOffset.current = offset;
    setSection(next);
  };
  useEffect(() => {
    if (!guidesEnabled && section === "guide") {
      requestedSection.current = "overview";
      currentScrollOffset.current = scrollOffsets.current.overview ?? -barInsets.top;
      // oxlint-disable-next-line react/set-state-in-effect -- When guides turn off, the tab and its saved scroll offset must switch to overview together.
      setSection("overview");
    }
  }, [guidesEnabled, section, barInsets.top, currentScrollOffset, requestedSection, scrollOffsets]);
  const linkReveal = usePullRequestLinkReveal({
    params,
    selectSection,
    showActivityLink: (kind) =>
      kind === "timeline" ? activityFilterState.showTimeline() : activityFilterState.showCommits(),
    clearActivityLink: activityFilterState.clearLink,
    list: (tab) => scrollViews.current[tab],
    topInset: barInsets.top,
    activity: activityContent,
  });
  const tabContent = activityContent;
  const filesY = useRef(0);
  const descriptionY = useRef(0);
  const pendingDescriptionJump = useRef(false);
  const pendingFilesJump = useRef(false);
  const detailAtom = composerPullRequests.detail(requestTarget(params));
  const result = useEnvironmentQuery(detailAtom);
  const pullRefresh = usePullToRefresh(detailAtom);
  const { refresh: refreshDetail } = result;
  useFocusEffect(refreshDetail);
  const pr = usePullRequestLiveChecks(params, result.data);
  const generation = queryGeneration(params.environmentId);
  const summary = queryDenied(result.cause) || (generation && generation !== "0:0:0")
    ? undefined : params.initialSummary;
  const identity = pr ?? summary;
  const terminology = sourceControlClients.get(identity?.provider).changeRequest;
  const permissions = usePullRequestPermissions(params, pr);
  const description = usePullRequestDescription(params, pr, permissions.canEditChangeRequest);
  const action = usePullRequestAction(params, pr);
  const maintainerEdits = usePullRequestMaintainerEdits(
    params,
    pr,
    permissions.canEditMaintainerEdits,
  );
  const showsDeleteBranch = pr !== null && canPerformPullRequestAction(pr, "delete-branch");
  const stateAction = pullRequestStateAction(pr, permissions.canWrite, action.busy);
  const runStateAction = () =>
    stateAction === "close"
      ? action.confirmClose()
      : action.confirm(
          "reopen",
          pullRequestActionLabel("reopen", terminology, gt),
          gt("Reopen this {singular}?", { singular: terminology.singular }),
        );
  const confirmDeleteBranch = () =>
    pr &&
    action.confirm(
      "delete-branch",
      pullRequestActionLabel("delete-branch", terminology, gt),
      gt("Delete {branch} from {repository}? Local branches and worktrees are not changed.", {
        branch: pr.headBranch,
        repository: pr.headRepositoryNameWithOwner ?? pr.repository,
      }),
    );
  const stack = usePullRequestStack(params, pr);
  const refreshActivity = useAtomRefresh(composerPullRequests.activity(requestTarget(params)));
  const refreshGuide = useAtomRefresh(composerPullRequests.reviewGuide(requestTarget(params)));
  const registry = use(RegistryContext);
  const refresh = () =>
    pullRefresh.onRefresh(async (signal) => {
      const target = requestTarget(params);
      await composerPullRequests.invalidate
        .run(registry, {
          environmentId: target.environmentId,
          input: { reference: target.input },
        })
        .catch(() => undefined);
      if (signal.aborted) return;
      if (guidesEnabled) refreshGuide();
      stack.refresh();
      refreshActivity();
      filesContent.refresh();
    });
  const jumpToFiles = () => {
    scrollViews.current.overview?.scrollToOffset({
      offset: bodyY.current + filesY.current - barInsets.top,
      animated: true,
    });
    pendingFilesJump.current = false;
  };
  const openFiles = () => {
    if (section === "overview") jumpToFiles();
    else {
      pendingFilesJump.current = true;
      selectSection("overview");
      if (filesY.current > 0) requestAnimationFrame(jumpToFiles);
    }
  };
  // Built outside the tab map: an update that leaves a tab's body as it was hands its list the
  // same element, so the list skips re-rendering the body.
  const overviewBody = (
    <View>
      {identity ? (
        <View>
          {pr ? (
            <PullRequestOverview
              pr={pr}
              description={description}
              params={params}
              stack={stack}
              descriptionExpanded={descriptionExpanded}
              onDescriptionExpandedChange={setDescriptionExpanded}
              onDescriptionLayout={(y) => {
                descriptionY.current = y;
              }}
              onDescriptionCollapse={() => {
                pendingDescriptionJump.current = true;
              }}
            />
          ) : summary ? (
            <PullRequestOverviewLoading summary={summary} params={params} stack={stack} />
          ) : null}
          <View
            className="mt-8 border-t border-border-subtle pt-3"
            onLayout={(event) => {
              filesY.current = event.nativeEvent.layout.y;
              if (pendingFilesJump.current) {
                requestAnimationFrame(() => {
                  if (requestedSection.current === "overview") jumpToFiles();
                });
              }
            }}
          >
            {filesContent.header}
          </View>
        </View>
      ) : null}
    </View>
  );
  const guideBody = guidesEnabled ? (
    <View>
      <PullRequestGuideContent params={params} visible={section === "guide"} />
    </View>
  ) : null;
  const activityBody = (
    <View>
      <PullRequestActivityFilters
        value={activityFilter}
        onChange={activityFilterState.setFilter}
        hiddenCount={tabContent.hiddenCount}
      />
      <PullRequestReadStatus
        pending={tabContent.pending}
        error={tabContent.error}
        unavailable={tabContent.unavailable}
        terminology={terminology}
      />
    </View>
  );
  return (
    <PullRequestMarkdownRepository params={params} changeRequest={pr}>
      <View className={Platform.OS === "android" ? "flex-1 bg-header" : "flex-1 bg-screen"}>
        <NativeStackScreenOptions
          options={{
            title: `#${params.number}`,
            headerTitle: `#${params.number}`,
            unstable_headerSubtitle: connected
              ? params.repository
              : gt("{repository} · Offline", { repository: params.repository }),
            unstable_headerLeftItems: layout.usesSplitView ? () => [sidebarHeaderItem] : undefined,
          }}
          optionsVersion={[layout.usesSplitView, sidebarHeaderItem]}
        />
        {Platform.OS === "android" ? (
          <AndroidScreenHeader
            title={
              connected ? `#${params.number}` : gt("#{number} · Offline", { number: params.number })
            }
            subtitle={params.repository}
            onBack={layout.usesSplitView ? undefined : returnToList}
            leading={layout.usesSplitView ? <AndroidWorkspaceSidebarButton /> : undefined}
            actions={[
              ...(permissions.verdicts.length
                ? [
                    {
                      accessibilityLabel: gt("Submit review"),
                      icon: "text.bubble" as const,
                      onPress: () =>
                        navigation.navigate("PullRequestReview", { ...params, mode: "review" }),
                    },
                  ]
                : []),
              ...(permissions.canComment
                ? [
                    {
                      accessibilityLabel: gt("Add comment"),
                      icon: "plus.bubble" as const,
                      onPress: () =>
                        navigation.navigate("PullRequestReview", { ...params, mode: "comment" }),
                    },
                  ]
                : []),
              ...(permissions.canEditChangeRequest
                ? [
                    {
                      accessibilityLabel: gt("Edit title"),
                      icon: "pencil" as const,
                      overflowOnly: true,
                      onPress: () =>
                        navigation.navigate("PullRequestEdit", { ...params, field: "title" }),
                    },
                    {
                      accessibilityLabel: gt("Edit description"),
                      icon: "doc.text" as const,
                      disabled: description.pending,
                      subtitle: description.pending ? gt("Saving…") : undefined,
                      overflowOnly: true,
                      onPress: () =>
                        navigation.navigate("PullRequestEdit", { ...params, field: "body" }),
                    },
                  ]
                : []),
              ...(maintainerEdits.visible
                ? [
                    {
                      accessibilityLabel: gt("Allow edits from maintainers"),
                      icon: "pencil" as const,
                      selected: maintainerEdits.value,
                      disabled: maintainerEdits.saving,
                      subtitle: maintainerEdits.subtitle,
                      overflowOnly: true,
                      onPress: maintainerEdits.toggle,
                    },
                  ]
                : []),
              ...(identity
                ? [
                    {
                      accessibilityLabel: openOnProviderLabel(identity.provider, gt),
                      icon: "arrow.up.right" as const,
                      onPress: () => void tryOpenExternalUrl(identity.url),
                    },
                    {
                      accessibilityLabel: gt("Copy link"),
                      icon: "link" as const,
                      overflowOnly: true,
                      onPress: () => copyPullRequestLink(identity),
                    },
                    {
                      accessibilityLabel: gt("Share…"),
                      icon: "square.and.arrow.up" as const,
                      overflowOnly: true,
                      onPress: () => sharePullRequestLink(identity),
                    },
                  ]
                : []),
              ...(stateAction
                ? [
                    {
                      accessibilityLabel: pullRequestActionLabel(stateAction, terminology, gt),
                      icon: PR_ACTION_ICONS[stateAction],
                      destructive: stateAction === "close",
                      overflowOnly: true,
                      onPress: runStateAction,
                    },
                  ]
                : []),
              ...(showsDeleteBranch
                ? [
                    {
                      accessibilityLabel: pullRequestActionLabel("delete-branch", terminology, gt),
                      icon: PR_ACTION_ICONS["delete-branch"],
                      disabled: !action.available("delete-branch"),
                      destructive: true,
                      overflowOnly: true,
                      onPress: confirmDeleteBranch,
                    },
                  ]
                : []),
            ]}
          />
        ) : null}
        <Toolbar placement="right">
          <Toolbar.Menu
            title={capitalizeTerm(terminology.singular)}
            accessibilityLabel={gt("{term} actions", {
              term: capitalizeTerm(terminology.singular),
            })}
            icon="ellipsis"
          >
            {permissions.verdicts.length ? (
              <Toolbar.MenuAction
                icon="text.bubble"
                onPress={() =>
                  navigation.navigate("PullRequestReview", { ...params, mode: "review" })
                }
              >
                <Toolbar.Label>{gt("Submit review")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {permissions.canComment ? (
              <Toolbar.MenuAction
                icon="plus.bubble"
                onPress={() =>
                  navigation.navigate("PullRequestReview", { ...params, mode: "comment" })
                }
              >
                <Toolbar.Label>{gt("Add comment")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {permissions.canEditChangeRequest ? (
              <Toolbar.MenuAction
                icon="pencil"
                onPress={() =>
                  navigation.navigate("PullRequestEdit", { ...params, field: "title" })
                }
              >
                <Toolbar.Label>{gt("Edit title")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {permissions.canEditChangeRequest ? (
              <Toolbar.MenuAction
                icon="doc.text"
                disabled={description.pending}
                subtitle={description.pending ? gt("Saving…") : undefined}
                onPress={() => navigation.navigate("PullRequestEdit", { ...params, field: "body" })}
              >
                <Toolbar.Label>{gt("Edit description")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {maintainerEdits.visible ? (
              <Toolbar.MenuAction
                icon="pencil"
                isOn={maintainerEdits.value}
                disabled={maintainerEdits.saving}
                subtitle={maintainerEdits.subtitle}
                onPress={maintainerEdits.toggle}
              >
                <Toolbar.Label>{gt("Allow edits from maintainers")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {identity ? (
              <Toolbar.MenuAction
                icon="arrow.up.right"
                onPress={() => void tryOpenExternalUrl(identity.url)}
              >
                <Toolbar.Label>{openOnProviderLabel(identity.provider, gt)}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {identity ? (
              <Toolbar.MenuAction icon="link" onPress={() => copyPullRequestLink(identity)}>
                <Toolbar.Label>{gt("Copy link")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {identity ? (
              <Toolbar.MenuAction
                icon="square.and.arrow.up"
                onPress={() => sharePullRequestLink(identity)}
              >
                <Toolbar.Label>{gt("Share…")}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {stateAction ? (
              <Toolbar.MenuAction
                icon={PR_ACTION_ICONS[stateAction]}
                destructive={stateAction === "close"}
                onPress={runStateAction}
              >
                <Toolbar.Label>{pullRequestActionLabel(stateAction, terminology, gt)}</Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
            {showsDeleteBranch ? (
              <Toolbar.MenuAction
                icon={PR_ACTION_ICONS["delete-branch"]}
                destructive
                disabled={!action.available("delete-branch")}
                subtitle={
                  action.busy
                    ? gt("Deleting…")
                    : connected
                      ? pr.headBranch
                      : gt("Reconnect to delete this branch.")
                }
                onPress={confirmDeleteBranch}
              >
                <Toolbar.Label>
                  {pullRequestActionLabel("delete-branch", terminology, gt)}
                </Toolbar.Label>
              </Toolbar.MenuAction>
            ) : null}
          </Toolbar.Menu>
        </Toolbar>
        <View
          style={{
            flex: 1,
            marginHorizontal: Platform.OS === "android" && layout.usesSplitView ? 4 : 0,
          }}
          className={
            Platform.OS === "android"
              ? "overflow-hidden rounded-t-[28px] bg-sheet-solid"
              : undefined
          }
          onLayout={(event) => setViewportHeight(event.nativeEvent.layout.height)}
        >
          {(["overview", "guide", "activity"] as const)
            .filter((tab) => tab !== "guide" || guidesEnabled)
            .map((tab) => (
              <View
                key={tab}
                style={[StyleSheet.absoluteFill, { opacity: section === tab ? 1 : 0 }]}
                pointerEvents={section === tab ? "auto" : "none"}
                accessibilityElementsHidden={section !== tab}
                importantForAccessibility={section === tab ? "auto" : "no-hide-descendants"}
              >
                <AnimatedLegendList
                  ref={listRefs[tab]}
                  // LegendList keeps its first offset, which may have the window's inset rather than the header's.
                  onScrollBeginDrag={tab === "activity" ? linkReveal.release : undefined}
                  onScroll={(event) => {
                    const offset = event.nativeEvent.contentOffset.y;
                    scrollOffsets.current[tab] = offset;
                    if (requestedSection.current === tab) currentScrollOffset.current = offset;
                  }}
                  className="flex-1"
                  renderScrollComponent={
                    Platform.OS === "ios" ? PullRequestTabScrollView : undefined
                  }
                  // UIKit owns the bar's inset, so a minimizing bar and a resized column
                  // move the list in the same frame as the bar.
                  contentInsetAdjustmentBehavior="automatic"
                  contentInsetStartAdjustment={barInsets.top}
                  scrollToOverflowEnabled
                  refreshControl={
                    <RefreshControl
                      refreshing={section === tab && pullRefresh.refreshing}
                      onRefresh={refresh}
                    />
                  }
                  alwaysBounceVertical
                  scrollsToTop={section === tab}
                  onContentSizeChange={() => {
                    if (tab === "activity") linkReveal.hold();
                    if (
                      tab !== "overview" ||
                      section !== "overview" ||
                      !pendingDescriptionJump.current
                    )
                      return;
                    pendingDescriptionJump.current = false;
                    // Collapse changes the scroll range; restore the heading after that layout commits.
                    scrollViews.current.overview?.scrollToOffset({
                      offset: bodyY.current + descriptionY.current - barInsets.top,
                      animated: false,
                    });
                  }}
                  contentContainerStyle={{
                    paddingHorizontal: 16,
                    paddingTop: 8,
                    paddingBottom: 24 + (Platform.OS === "android" ? toolbarHeight : 0),
                    // Short tabs must still be tall enough to preserve the collapsed header.
                    minHeight: Math.max(
                      0,
                      viewportHeight + headerHeight - barInsets.top - barInsets.bottom,
                    ),
                  }}
                  data={[
                    {
                      key: `${tab}:body`,
                      content:
                        tab === "overview"
                          ? overviewBody
                          : tab === "guide"
                            ? guideBody
                            : activityBody,
                    },
                    // Each tab has its own list, so rows keep their own keys and, unchanged,
                    // their identity: a list re-renders only the rows that changed.
                    ...(tab === "overview"
                      ? identity
                        ? filesContent.rows
                        : NO_TAB_ROWS
                      : tab === "activity"
                        ? tabContent.rows
                        : NO_TAB_ROWS),
                  ]}
                  keyExtractor={(row) => row.key}
                  getItemType={(row) => (row.key === `${tab}:body` ? row.key : tab)}
                  // Animating overview fights clipped markdown and collapse scroll correction; file rows can still fade.
                  itemLayoutAnimation={tab === "overview" ? undefined : PR_ROW_LAYOUT}
                  onLoad={() => setListAnimationsReady(true)}
                  renderItem={({ item }) => (
                    <Animated.View
                      key={item.key}
                      entering={
                        listAnimationsReady && item.key !== `${tab}:body` ? PR_ROW_ENTER : undefined
                      }
                      exiting={
                        listAnimationsReady && item.key !== `${tab}:body` ? PR_ROW_EXIT : undefined
                      }
                    >
                      <PullRequestMediaVisibleContext value={section === tab}>
                        {item.content}
                      </PullRequestMediaVisibleContext>
                    </Animated.View>
                  )}
                  recycleItems={false}
                  estimatedItemSize={tab === "overview" ? 64 : 220}
                  maintainVisibleContentPosition={false}
                  ListHeaderComponent={
                    <>
                      <PullRequestReadStatus
                        pending={result.isPending && !identity}
                        error={result.error}
                        terminology={terminology}
                      />
                      {identity ? (
                        <View
                          className="gap-5 pb-5"
                          onLayout={(event) => {
                            bodyY.current = event.nativeEvent.layout.height;
                            setHeaderHeight(event.nativeEvent.layout.height);
                          }}
                        >
                          <PullRequestIdentity pr={identity} params={params} />
                          <SegmentedControl
                            options={[
                              { value: "overview", label: gt("Overview") },
                              ...(guidesEnabled
                                ? [{ value: "guide" as const, label: gt("Guide") }]
                                : []),
                              { value: "activity", label: gt("Activity") },
                            ]}
                            selected={section}
                            onSelect={selectSection}
                            role="tab"
                            size="compact"
                          />
                        </View>
                      ) : null}
                    </>
                  }
                  ListFooterComponent={tab === "overview" ? filesContent.footer : null}
                />
              </View>
            ))}
        </View>
        <PullRequestActionToolbar
          pr={pr}
          params={params}
          onOpenFiles={openFiles}
          onHeightChange={setToolbarHeight}
        />
      </View>
    </PullRequestMarkdownRepository>
  );
}

type PullRequestFileRouteProps = StaticScreenProps<
  PullRequestDiffParams & {
    readonly path: string;
    readonly fileSelectionId?: string;
    readonly replacingDraftId?: string;
    readonly focus?: GuideDiffFocus;
  }
>;

export function PullRequestFileRouteScreen(props: PullRequestFileRouteProps) {
  const gt = useSafeGT();
  const navigation =
    useNavigation<NativeStackNavigationProp<ReactNavigation.RootParamList, "PullRequestFile">>();
  const ready = usePullRequestDiffEntry(navigation);
  const generation = useQueryGenerations([props.route.params.environmentId]);
  if (ready) return <PullRequestFileRouteContent key={generation} {...props} />;
  const title = props.route.params.commit ? gt("Commit changes") : gt("Changes");
  return (
    <View className="flex-1 bg-screen">
      <NativeStackScreenOptions options={{ title, headerTitle: title }} />
      {Platform.OS === "android" ? (
        <AndroidScreenHeader title={title} onBack={() => navigation.goBack()} />
      ) : null}
      <NativeHeaderTopInset className="flex-1 items-center justify-center">
        <AppActivityIndicator accessibilityLabel={gt("Loading changes")} />
      </NativeHeaderTopInset>
    </View>
  );
}

function PullRequestFileRouteContent({ route }: PullRequestFileRouteProps) {
  const gt = useSafeGT();
  const { layout } = useAdaptiveWorkspaceLayout();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const [toolbarHeight, setToolbarHeight] = usePullRequestToolbarHeight(insets.bottom);
  const commit = route.params.commit;
  const detail = useEnvironmentQuery(composerPullRequests.detail(requestTarget(route.params)));
  const terminology = sourceControlClients.get(
    (detail.data ?? route.params.initialSummary)?.provider,
  ).changeRequest;
  const scopeKey = pullRequestReviewKey(route.params);
  const [diffHead, setDiffHead] = useState({ scopeKey, sha: detail.data?.headSha ?? null });
  if (diffHead.scopeKey !== scopeKey || (!diffHead.sha && detail.data?.headSha))
    setDiffHead({ scopeKey, sha: detail.data?.headSha ?? null });
  const staleDiff = Boolean(
    !commit && diffHead.sha && detail.data?.headSha && diffHead.sha !== detail.data.headSha,
  );
  const result = usePullRequestDiff(route.params, terminology, {
    staleDiff,
    headSha: detail.data?.headSha,
  });
  const link = Link.fileRouteLink(
    route.params,
    result.parsed.kind === "files" ? result.parsed.files : null,
  );
  const filter = usePullRequestFileFilter(
    result.parsed,
    link.path ?? (route.params.focus ? route.params.path : undefined),
  );
  const { refresh: refreshDetail } = detail;
  useFocusEffect(refreshDetail);
  const { loadMore } = result;
  const parsed = filter.parsed;
  const reviewDraft = usePullRequestReviewDraft(route.params);
  const viewed = usePullRequestFilesViewed(route.params, commit ? null : detail.data);
  const [commitViewedPaths, setCommitViewedPaths] = useState<ReadonlySet<string>>(() => new Set());
  const permissions = usePullRequestPermissions(route.params, detail.data);
  const canCommentOnDiff =
    permissions.canInlineComment &&
    !commit &&
    !staleDiff &&
    !detail.isPending &&
    !result.isPending &&
    !result.withheldRefetching &&
    !result.error;
  const activity = useEnvironmentQuery(composerPullRequests.activity(requestTarget(route.params)));
  const baseData = useMemo(() => getCachedNativeReviewDiffData({ parsedDiff: parsed }), [parsed]);
  const highlightFiles = usePullRequestDiffHighlightFiles(route.params, parsed, baseData.files);
  const data = useMemo(
    () =>
      annotatePullRequestDiff(
        { ...baseData, files: highlightFiles },
        staleDiff || commit ? [] : (activity.data?.reviewThreads ?? []),
        commit ? [] : reviewDraft.draft.comments,
        diffHead.sha ?? undefined,
      ),
    [
      baseData,
      highlightFiles,
      staleDiff,
      commit,
      activity.data?.reviewThreads,
      reviewDraft.draft.comments,
      diffHead.sha,
    ],
  );
  const viewedIds = data.files
    .filter((file) => (commit ? commitViewedPaths.has(file.path) : viewed.isViewed(file.path)))
    .map((file) => file.id);
  const [selectedRowId, setSelectedRowId] = useState<string | null>(null);
  const selectedRow = data.rows.find((row) => row.id === selectedRowId);
  const selectedFile = data.files.find((file) => file.id === selectedRow?.fileId);
  const { draftId: replacingDraftId, resetOnReload } = reviewDraftReplacement(
    reviewDraft.draft,
    reviewDraft.ready ? diffHead.sha : null,
    route.params.replacingDraftId,
  );
  const commentOnLine = (rowId = selectedRowId) => {
    const row = data.rows.find((row) => row.id === rowId);
    const file = data.files.find((file) => file.id === row?.fileId);
    if (!row || !file || !diffHead.sha || !canCommentOnDiff) return;
    const position = reviewPosition(row);
    if (!position) return;
    const oldPath =
      parsed.kind === "files"
        ? parsed.files.find((entry) => entry.id === file.id)?.previousPath
        : null;
    navigation.navigate("PullRequestInlineComment", {
      ...route.params,
      ...(replacingDraftId ? { draftId: replacingDraftId } : {}),
      path: file.path,
      ...(oldPath ? { oldPath } : {}),
      position,
      headSha: diffHead.sha,
      code: row.content ?? "",
    });
  };
  const [pickedPath, setJumpPath] = useState<string | null>(null);
  const jumpPath = pickedPath ?? link.path ?? route.params.path;
  const requestedFile =
    result.parsed.kind === "files"
      ? result.parsed.files.find((file) => file.path === jumpPath)
      : undefined;
  const targetFile =
    data.files.find((file) => file.path === jumpPath) ??
    (link.anchor?.kind === "diff" && !link.path
      ? undefined
      : !jumpPath || requestedFile
        ? data.files[0]
        : undefined);
  const focus =
    route.params.focus ?? (pickedPath === null ? Link.linkedDiffFocus(link.anchor) : undefined);
  const focusedRows = guideFocusedRows(data.rows, targetFile?.id, focus);
  const focusIndex = focusedRows.length
    ? data.rows.findIndex((row) => row.id === focusedRows[0]?.id)
    : -1;
  const [collapsedIds, setCollapsedIds] = useState<readonly string[]>(EMPTY_IDS);
  const [visibleFileId, setVisibleFileId] = useState<string | null>(null);
  const nativeView = useRef<NativeReviewDiffViewHandle>(null);
  // Native applies the entry destination before its first viewport. Imperative
  // jumps below are for subsequent selections and filter changes only.
  // A diff link names its file only once the diff loads, so that first jump is imperative too.
  const jumpStarted = useRef(link.anchor?.kind !== "diff" || targetFile !== undefined);
  const lastSelection = useRef({ path: route.params.path, id: route.params.fileSelectionId });
  useEffect(() => {
    if (
      lastSelection.current.path === route.params.path &&
      lastSelection.current.id === route.params.fileSelectionId
    )
      return;
    lastSelection.current = { path: route.params.path, id: route.params.fileSelectionId };
    if (route.params.focus) navigation.setParams({ focus: undefined });
    setJumpPath(route.params.path);
    setSelectedRowId(null);
    jumpStarted.current = false;
    const file = data.files.find((entry) => entry.path === route.params.path);
    if (!file || !nativeView.current) return;
    setCollapsedIds((ids) => ids.filter((id) => id !== file.id));
    jumpStarted.current = true;
    void nativeView.current.scrollToFile(file.id, false).catch(() => {
      jumpStarted.current = false;
    });
  }, [route.params.path, route.params.fileSelectionId, route.params.focus, data.files, navigation]);
  const appliedFilter = useRef(filter.hideTestFiles);
  useEffect(() => {
    if (appliedFilter.current === filter.hideTestFiles) return;
    appliedFilter.current = filter.hideTestFiles;
    if (
      result.parsed.kind === "files" &&
      result.parsed.files.some((file) => isPullRequestTestFile(file.path))
    ) {
      jumpStarted.current = false;
    }
  }, [filter.hideTestFiles, result.parsed]);
  const { nativeReviewDiffStyle } = useAppearanceCodeSurface();
  const { themeAppearance, appearance, setCodeWordBreak } = useAppearancePreferences();
  const bridge = useNativeReviewDiffBridge({
    threadKey: null,
    sectionId: `pull-request:${route.params.repository}:${route.params.number}:${commit ?? "all"}`,
    diff: result.patch,
    overlayKey: result.withheldOverlayKey,
    data,
    collapsedFileIds: collapsedIds,
    viewedFileIds: viewedIds,
    selectedRowIds: selectedRowId ? [selectedRowId] : focusedRows.map((row) => row.id),
    canHighlight: true,
  });
  const [NativeDiffView] = useState(() => resolveNativeReviewDiffView());
  useEffect(() => {
    if (!targetFile) loadMore();
  }, [targetFile, loadMore]);
  const onDebug: NonNullable<NativeReviewDiffViewProps["onDebug"]> = (event) =>
    handlePullRequestDiffDebugEvent(event, {
      rowCount: data.rows.length,
      targetFileId: targetFile?.id,
      focusIndex,
      isIos: Platform.OS === "ios",
      nativeView,
      jumpStarted,
      onDebug: bridge.onDebug,
      loadMore,
    });
  const onToggleFile: NonNullable<NativeReviewDiffViewProps["onToggleFile"]> = (event) => {
    const id = event.nativeEvent.fileId;
    if (!id) return;
    setCollapsedIds((ids) =>
      ids.includes(id) ? ids.filter((value) => value !== id) : [...ids, id],
    );
  };
  const visibleFile = data.files.find((file) => file.id === visibleFileId) ?? targetFile;
  const toggleTestFiles = () => {
    setJumpPath(visibleFile?.path ?? route.params.path);
    setSelectedRowId(null);
    filter.toggle();
  };
  const title = commit ? gt("Commit changes") : gt("Changes");
  const lineCommentLabel = replacingDraftId
    ? gt("Move draft to this line")
    : gt("Add review comment");
  const seekingFile = !targetFile && result.nextCursor !== null;
  const loadingDiff = (result.isPending && !data.rows.length) || (seekingFile && !result.error);
  const diffUnavailable =
    detail.data?.capabilities.diff === false
      ? gt("Changed files aren't available on this host.")
      : null;
  const headerFileCountLabel =
    data.files.length === 1 ? gt("1 file") : gt("{count} files", { count: data.files.length });
  const headerHiddenLabel =
    filter.hideTestFiles && filter.hiddenCount
      ? filter.hiddenCount === 1
        ? gt("1 test hidden")
        : gt("{count} tests hidden", { count: filter.hiddenCount })
      : null;
  const headerBaseLabel = `${commit ? commit.slice(0, 7) : `#${route.params.number}`} · ${headerFileCountLabel}`;
  const hasTopBanner = Boolean(replacingDraftId || viewed.error || staleDiff);
  const hasReadStatusBanner = Boolean(diffUnavailable || loadingDiff || result.error);
  const hasAnyTopBanner = hasTopBanner || hasReadStatusBanner;
  return (
    <View className={Platform.OS === "android" ? "flex-1 bg-header" : "flex-1 bg-screen"}>
      <NativeStackScreenOptions
        options={{
          title,
          headerTitle: title,
          unstable_headerSubtitle: headerHiddenLabel
            ? `${headerBaseLabel} · ${headerHiddenLabel}`
            : headerBaseLabel,
        }}
      />
      {Platform.OS === "android" ? (
        <AndroidScreenHeader
          title={title}
          onBack={() => navigation.goBack()}
          trailing={
            <AndroidAnchoredMenu
              actions={[
                {
                  id: "word-wrap",
                  title: gt("Word wrap"),
                  image: "text.alignleft",
                  state: appearance.codeWordBreak ? "on" : "off",
                },
                {
                  id: "hide-tests",
                  title: gt("Hide test files"),
                  image: "line.3.horizontal.decrease",
                  state: filter.hideTestFiles ? "on" : "off",
                },
                ...(permissions.verdicts.length
                  ? [{ id: "submit-review", title: gt("Submit review"), image: "text.bubble" }]
                  : []),
                ...(permissions.canComment
                  ? [{ id: "comment-on-pr", title: gt("Add comment"), image: "plus.bubble" }]
                  : []),
                ...(selectedRow && selectedFile
                  ? [
                      ...(canCommentOnDiff ? [{ id: "comment", title: lineCommentLabel }] : []),
                      { id: "copy", title: gt("Copy line") },
                    ]
                  : []),
              ]}
              onPressAction={({ nativeEvent }) => {
                if (nativeEvent.event === "word-wrap") setCodeWordBreak(!appearance.codeWordBreak);
                else if (nativeEvent.event === "hide-tests") toggleTestFiles();
                else if (
                  nativeEvent.event === "submit-review" ||
                  nativeEvent.event === "comment-on-pr"
                )
                  navigation.navigate("PullRequestReview", {
                    ...route.params,
                    mode: nativeEvent.event === "submit-review" ? "review" : "comment",
                  });
                else if (nativeEvent.event === "comment") commentOnLine();
                else void Clipboard.setStringAsync(selectedRow?.content ?? "");
              }}
            >
              {(open) => (
                <IconButton
                  icon="ellipsis"
                  accessibilityLabel={gt("Diff options")}
                  onPress={open}
                />
              )}
            </AndroidAnchoredMenu>
          }
        />
      ) : null}
      <Toolbar placement="right">
        <Toolbar.Menu title={gt("Diff options")} accessibilityLabel={gt("Diff options")} icon="ellipsis">
          {permissions.verdicts.length ? (
            <Toolbar.MenuAction
              icon="text.bubble"
              onPress={() =>
                navigation.navigate("PullRequestReview", { ...route.params, mode: "review" })
              }
            >
              <Toolbar.Label>{gt("Submit review")}</Toolbar.Label>
            </Toolbar.MenuAction>
          ) : null}
          {permissions.canComment ? (
            <Toolbar.MenuAction
              icon="plus.bubble"
              onPress={() =>
                navigation.navigate("PullRequestReview", { ...route.params, mode: "comment" })
              }
            >
              <Toolbar.Label>{gt("Add comment")}</Toolbar.Label>
            </Toolbar.MenuAction>
          ) : null}
          <Toolbar.MenuAction
            icon="text.alignleft"
            isOn={appearance.codeWordBreak}
            onPress={() => setCodeWordBreak(!appearance.codeWordBreak)}
          >
            <Toolbar.Label>{gt("Word wrap")}</Toolbar.Label>
          </Toolbar.MenuAction>
          <Toolbar.MenuAction
            icon="line.3.horizontal.decrease"
            isOn={filter.hideTestFiles}
            onPress={toggleTestFiles}
          >
            <Toolbar.Label>{gt("Hide test files")}</Toolbar.Label>
          </Toolbar.MenuAction>
          {selectedRow && selectedFile && canCommentOnDiff ? (
            <Toolbar.MenuAction icon="bubble.left" onPress={() => commentOnLine()}>
              <Toolbar.Label>{lineCommentLabel}</Toolbar.Label>
            </Toolbar.MenuAction>
          ) : null}
          {selectedRow && selectedFile ? (
            <Toolbar.MenuAction
              icon="document.on.document"
              onPress={() => void Clipboard.setStringAsync(selectedRow.content ?? "")}
            >
              <Toolbar.Label>{gt("Copy line")}</Toolbar.Label>
            </Toolbar.MenuAction>
          ) : null}
        </Toolbar.Menu>
      </Toolbar>
      {hasTopBanner ? (
        <NativeHeaderTopInset flex={false}>
          {replacingDraftId ? (
            <Text className="px-4 py-2 text-xs text-foreground-muted">
              {gt("Select a current line, then choose “Move draft to this line” from its menu.")}
            </Text>
          ) : null}
          {viewed.error ? (
            <Text className="px-4 py-2 text-xs text-danger-foreground">{viewed.error}</Text>
          ) : null}
          {staleDiff ? (
            <View className="flex-row items-center gap-2 px-4 py-2">
              <Text className="min-w-0 flex-1 text-xs text-foreground-muted">
                {gt("The branch changed. Reload before adding line comments.")}
              </Text>
              <Button
                label={gt("Reload changes")}
                onPress={() => {
                  if (resetOnReload) navigation.setParams(resetOnReload);
                  result.refresh();
                  setDiffHead({ scopeKey, sha: detail.data?.headSha ?? null });
                  jumpStarted.current = false;
                  setSelectedRowId(null);
                  setCollapsedIds(EMPTY_IDS);
                }}
              />
            </View>
          ) : null}
        </NativeHeaderTopInset>
      ) : null}
      <View
        className={
          Platform.OS === "android"
            ? "flex-1 overflow-hidden rounded-t-[28px] bg-sheet-solid"
            : "flex-1"
        }
        collapsable={false}
        style={{ marginHorizontal: Platform.OS === "android" && layout.usesSplitView ? 4 : 0 }}
      >
        {hasReadStatusBanner ? (
          <NativeHeaderTopInset enabled={!hasTopBanner} flex={false}>
            <PullRequestReadStatus
              pending={loadingDiff}
              error={result.error}
              unavailable={diffUnavailable}
              terminology={terminology}
            />
          </NativeHeaderTopInset>
        ) : null}
        {NativeDiffView && data.rows.length && !seekingFile ? (
          <View className="flex-1" collapsable={false}>
            <NativeDiffView
              {...pullRequestDiffInitialPosition(targetFile?.id, focusIndex)}
              nativeViewRef={nativeView}
              refreshing={result.refreshing}
              onPullToRefresh={result.onPullRefresh}
              style={StyleSheet.absoluteFill}
              rowsJson={bridge.rowsJson}
              themeJson={bridge.themeJson}
              styleJson={bridge.styleJson}
              tokensPatchJson={bridge.tokensPatchJson}
              tokensResetKey={bridge.tokensResetKey}
              collapsedFileIdsJson={bridge.collapsedFileIdsJson}
              onDebug={onDebug}
              {...(Platform.OS === "ios" ? { showsViewedCheckbox: Boolean(commit) || viewed.canToggle } : {})}
              viewedFileIdsJson={bridge.viewedFileIdsJson}
              selectedRowIdsJson={bridge.selectedRowIdsJson}
              onPressLine={(event) => {
                const rowId = event.nativeEvent.rowId ?? null;
                setSelectedRowId(rowId);
                if (event.nativeEvent.gesture !== "longPress") commentOnLine(rowId);
              }}
              onToggleViewedFile={(event) => {
                const file = data.files.find((file) => file.id === event.nativeEvent.fileId);
                if (!file || (!commit && !viewed.canToggle)) return;
                const wasViewed = commit
                  ? commitViewedPaths.has(file.path)
                  : viewed.isViewed(file.path);
                setCollapsedIds((ids) =>
                  wasViewed
                    ? ids.filter((id) => id !== file.id)
                    : ids.includes(file.id)
                      ? ids
                      : [...ids, file.id],
                );
                if (commit)
                  setCommitViewedPaths((current) => {
                    const next = new Set(current);
                    if (next.has(file.path)) next.delete(file.path);
                    else next.add(file.path);
                    return next;
                  });
                else void viewed.toggle(file.path);
              }}
              onPressNotice={(event) => {
                const file = data.files.find((file) => file.id === event.nativeEvent.fileId);
                if (file && !staleDiff) result.loadWithheldFile(file.path);
              }}
              onToggleComment={(event) => {
                const id = event.nativeEvent.commentId;
                if (id?.startsWith("discussion:"))
                  navigation.navigate("PullRequestDiscussion", {
                    ...route.params,
                    discussionId: id.slice("discussion:".length),
                  });
                if (id?.startsWith("draft:")) {
                  const draft = reviewDraft.draft.comments.find(
                    (draft) => draft.id === id.slice("draft:".length),
                  );
                  if (draft)
                    navigation.navigate("PullRequestInlineComment", {
                      ...route.params,
                      ...draft,
                      draftId: draft.id,
                    });
                }
              }}
              onToggleFile={onToggleFile}
              onVisibleFileChange={(event) => setVisibleFileId(event.nativeEvent.fileId ?? null)}
              appearanceScheme={themeAppearance}
              rowHeight={nativeReviewDiffStyle.rowHeight}
              contentWidth={NATIVE_REVIEW_DIFF_CONTENT_WIDTH}
              contentInsetTop={Platform.OS === "ios" ? (hasAnyTopBanner ? 0 : insets.top) : undefined}
              contentInsetBottom={Platform.OS === "android" ? toolbarHeight : insets.bottom}
              contentResetKey={`pull-request:${route.params.environmentId}:${route.params.repository}:${route.params.number}:${commit ?? "all"}`}
            />
          </View>
        ) : filter.hiddenCount > 0 &&
          !data.rows.length &&
          !result.isPending &&
          !result.error &&
          !seekingFile ? (
          <NativeHeaderTopInset enabled={!hasAnyTopBanner} flex={false}>
            <EmptyState
              title={gt("Only test files changed")}
              detail={gt("Test files are hidden from this review.")}
              action={<Button label={gt("Show test files")} tone="contrast" onPress={filter.showAll} />}
              variant="plain"
            />
          </NativeHeaderTopInset>
        ) : !result.isPending && !result.error && !seekingFile ? (
          <NativeHeaderTopInset enabled={!hasAnyTopBanner} flex={false}>
            <EmptyState
              title={gt("Diff unavailable")}
              detail={gt("Open this {singular} on its provider to view the changes.", {
                singular: terminology.singular,
              })}
              variant="plain"
            />
          </NativeHeaderTopInset>
        ) : null}
        {result.nextCursor && result.isPending && data.rows.length && !seekingFile ? (
          <View className="flex-row items-center justify-center gap-2 py-2">
            <AppActivityIndicator size="small" />
            <Text className="text-xs text-foreground-muted">{gt("Loading more files…")}</Text>
          </View>
        ) : null}
        {result.error && result.nextCursor ? (
          <View className="self-center">
            <Button label={gt("Retry loading remaining files")} tone="text" onPress={result.retry} />
          </View>
        ) : null}
        {parsed.kind === "files" && parsed.notice ? (
          <Text className="px-4 py-2 text-2xs text-foreground-muted">{parsed.notice}</Text>
        ) : null}
      </View>
      <PullRequestActionToolbar
        pr={detail.data}
        params={route.params}
        filePath={visibleFile?.path}
        onOpenFiles={() => navigation.navigate("PullRequestFiles", route.params)}
        onHeightChange={setToolbarHeight}
      />
    </View>
  );
}
