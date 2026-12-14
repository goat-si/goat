import { Button } from "../../components/ui/Button";
import {
  applyPullRequestFilterChange,
  parsePullRequestQuery,
  pullRequestMenuFilters,
} from "@goat2/client/pull-request-query";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { StackActions, useNavigation } from "@react-navigation/native";
import { use, useCallback, useMemo, useRef, useState } from "react";
import { useAtomValue } from "@effect/atom-react";
import {
  Keyboard,
  Platform,
  RefreshControl,
  ScrollView,
  View,
  type ScrollViewProps,
} from "react-native";
import { NativeScrollViewMarker as ScrollViewMarker } from "../../native/NativeScrollViewMarker";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { useSafeGT } from "../../i18n/safeGT";
import { NativePrimaryColumnContext } from "../../native/v5-workspace-context";
import { useWorkspaceState } from "../../state/workspace";
import { useProjects } from "../../state/entities";
import { environmentServerConfigsAtom } from "../../state/server";
import { PullRequestListRow } from "./PullRequestListRow";
import { PullRequestListFilters } from "./PullRequestListFilters";
import { PullRequestCardRow } from "./PullRequestControls";
import { PullRequestSavedViewsMenu } from "./PullRequestSavedViewsMenu";
import { usePullRequestList } from "./usePullRequestList";
import { usePullRequestListControls } from "./usePullRequestListControls";
import { usePullRequestListActions } from "./usePullRequestListActions";
import {
  distinctIgnoringCase,
  filterPullRequestList,
  pullRequestListFacets,
  pullRequestListInput,
  pullRequestListRowsAreEqual,
  scopedPullRequestListKey as pullRequestKey,
  type EnvironmentPullRequestListEntry,
  withoutScratchProjectScope,
  pullRequestProjectChoices,
  pullRequestListErrorMessages,
} from "./pullRequestList";
import { useDebouncedValue } from "../../state/queries";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { useSearchScrollRestoration } from "../workspace/useSearchScrollRestoration";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

function PullRequestScrollView(props: ScrollViewProps) {
  return (
    <ScrollViewMarker style={{ flex: 1 }}>
      <ScrollView {...props} />
    </ScrollViewMarker>
  );
}

function PullRequestListErrors(props: { readonly messages: readonly string[] }) {
  const [expanded, setExpanded] = useState(false);
  const title = `${props.messages.length} ${props.messages.length === 1 ? "error" : "errors"} loading pull requests`;
  return (
    <View>
      <PullRequestCardRow
        title={title}
        icon="exclamationmark.triangle"
        compact
        last
        expanded={expanded}
        accessibilityLabel={`${title}. ${expanded ? "Hide" : "Show"} details`}
        onPress={() => setExpanded((value) => !value)}
      />
      {expanded ? (
        <Text selectable className="px-4 pb-3 text-sm text-foreground-muted">
          {props.messages.join("\n")}
        </Text>
      ) : null}
    </View>
  );
}

export function PullRequestsScreen(
  props: {
    readonly sidebar?: boolean;
    readonly pushed?: boolean;
    readonly selectedPullRequestKey?: string | null;
  } = {},
) {
  const navigation = useNavigation();
  const primaryColumn = use(NativePrimaryColumnContext);
  const workspace = useWorkspaceTabs()!;
  const { environments } = useWorkspaceState();
  const configs = useAtomValue(environmentServerConfigsAtom);
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [initialOffset] = useState(() => workspace.getScrollOffset("pullRequests"));
  const listRef = useRef<LegendListRef>(null);
  const tab = workspace.state.tabs.pullRequests;
  const maintainVisiblePosition = useMemo(
    () => ({
      data: tab.searchMode === "resting",
      shouldRestorePosition: () => workspace.getScrollOffset("pullRequests") > 0,
    }),
    [tab.searchMode, workspace],
  );
  const debouncedQuery = useDebouncedValue(tab.query.trim(), 180);
  const query = tab.searchMode === "resting" ? "" : debouncedQuery;
  const typedQuery = tab.searchMode === "resting" ? "" : tab.query;
  const listControls = usePullRequestListControls();
  const selectedEnvironmentId = listControls.environmentId;
  const environmentId = environments.some((item) => item.environmentId === selectedEnvironmentId)
    ? selectedEnvironmentId
    : null;
  const selectDetail = useSelectWorkspaceDetail();
  const selectPullRequest = useCallback(
    (item: EnvironmentPullRequestListEntry) => {
      Keyboard.dismiss();
      const params = {
        environmentId: String(item.environmentId),
        projectId: String(item.projectId),
        repository: item.repository,
        number: item.number,
        host: item.host,
        initialSummary: item,
      };
      if (props.pushed) {
        navigation.dispatch(StackActions.push("PullRequest", params));
        return;
      }
      selectDetail({ name: "PullRequest", params });
    },
    [navigation, props.pushed, selectDetail],
  );
  const allProjects = useProjects();
  const savedControls = listControls.controlsFor(environmentId);
  const controls = useMemo(
    () => withoutScratchProjectScope(savedControls, allProjects),
    [allProjects, savedControls],
  );
  const targets = useMemo(
    () =>
      environments
        .filter(
          (environment) =>
            environment.isEnabled !== false &&
            environment.connectionState !== "unsupported" &&
            (configs.get(environment.environmentId)?.environment.capabilities.pullRequests === true ||
              (!configs.has(environment.environmentId) && environment.connectionState !== "error")) &&
            (environmentId === null || environment.environmentId === environmentId) &&
            (!controls.projectEnvironmentId ||
              environment.environmentId === controls.projectEnvironmentId),
        )
        .sort((left, right) => left.environmentId.localeCompare(right.environmentId))
        .map((environment) => ({
          environmentId: environment.environmentId,
          input: pullRequestListInput(controls, query),
          ...(!configs.has(environment.environmentId) ? { cacheOnly: true } : {}),
        })),
    [environments, environmentId, configs, controls, query],
  );
  const environmentLabels = useMemo(
    () => new Map(environments.map((item) => [item.environmentId, item.environmentLabel])),
    [environments],
  );
  const result = usePullRequestList(targets, environmentLabels);
  const connectedTargets = targets.filter((target) => !target.cacheOnly &&
    environments.some(
      (environment) =>
        environment.environmentId === target.environmentId &&
        environment.connectionState === "connected",
    ),
  );
  const { actions, select, busyKey } = usePullRequestListActions(
    connectedTargets.map((target) => target.environmentId),
    result.updateEntry,
    { pushed: props.pushed },
  );
  const sidebar = props.sidebar === true || primaryColumn !== null;
  const selectedKey = props.selectedPullRequestKey ?? primaryColumn?.selectedPullRequestKey;
  const connectedKey = connectedTargets.map((target) => target.environmentId).join("\n");
  const entries = useMemo(
    () =>
      filterPullRequestList(
        result.entries,
        controls,
        result.data?.viewers ?? {},
        query,
        result.data.localSearchHosts,
        new Set(connectedKey.split("\n")),
      ),
    [result.entries, controls, query, result.data, connectedKey],
  );
  const facets = useMemo(() => pullRequestListFacets(result.entries), [result.entries]);
  const [knownFacets, setKnownFacets] = useState({ environmentId, source: facets, ...facets });
  if (knownFacets.environmentId !== environmentId || knownFacets.source !== facets) {
    setKnownFacets((previous) => ({
      source: facets,
      environmentId,
      authors: distinctIgnoringCase([
        ...(previous.environmentId === environmentId ? previous.authors : []),
        ...facets.authors,
      ]).sort(),
      labels: distinctIgnoringCase([
        ...(previous.environmentId === environmentId ? previous.labels : []),
        ...facets.labels,
      ]).sort(),
      labelColors: {
        ...facets.labelColors,
        ...(previous.environmentId === environmentId ? previous.labelColors : {}),
      },
    }));
  }
  const labelColors =
    knownFacets.environmentId === environmentId ? knownFacets.labelColors : facets.labelColors;
  const projects = pullRequestProjectChoices(allProjects, {
    environmentId,
    controls,
    environmentLabels: new Map(
      environments.map((item) => [item.environmentId, item.environmentLabel]),
    ),
    servesPullRequests: (id) => configs.get(id)?.environment.capabilities.pullRequests === true,
  });
  const renderPullRequest = useCallback(
    ({ item }: { readonly item: EnvironmentPullRequestListEntry }) => (
      <PullRequestListRow
        item={item}
        onSelect={selectPullRequest}
        getActions={actions}
        onAction={select}
        busy={busyKey === pullRequestKey(item)}
        selected={selectedKey === pullRequestKey(item)}
        sidebar={sidebar}
      />
    ),
    [selectPullRequest, selectedKey, actions, select, busyKey, sidebar],
  );
  useSearchScrollRestoration(tab.searchMode, () => {
    void listRef.current?.scrollToOffset({
      offset: tab.scrollOffset - (Platform.OS === "ios" ? insets.top : 0),
      animated: false,
    });
  });

  return (
    <View className={sidebar ? "flex-1 bg-drawer" : "flex-1 bg-screen"}>
      <LegendList
        ref={listRef}
        data={entries}
        extraData={`${selectedKey}:${busyKey}`}
        keyExtractor={pullRequestKey}
        itemsAreEqual={pullRequestListRowsAreEqual}
        estimatedItemSize={88}
        drawDistance={1_000}
        maintainVisibleContentPosition={result.continued ? maintainVisiblePosition : false}
        onEndReached={() => void result.loadMore()}
        onEndReachedThreshold={0.5}
        onViewableItemsChanged={result.onViewableItemsChanged}
        refreshControl={
          <RefreshControl
            refreshing={result.refreshing}
            onRefresh={() => void result.onRefresh()}
            // The list already accounts for the navigation header in its content inset.
            progressViewOffset={Platform.OS === "ios" ? 60 : undefined}
          />
        }
        alwaysBounceVertical
        // Android flashes a list's scrollbar whenever it becomes visible, which was every return
        // to this tab. The thread list shows none either.
        showsVerticalScrollIndicator={Platform.OS !== "android"}
        recycleItems
        renderScrollComponent={Platform.OS === "ios" ? PullRequestScrollView : undefined}
        // UIKit owns the bar's inset, so a minimizing bar and a resized column move
        // the list in the same frame as the bar.
        contentInsetAdjustmentBehavior="automatic"
        // A plain offset: LegendList adds the list header to an index-based restore, which
        // landed every return one header lower.
        initialScrollOffset={
          initialOffset > 0 ? initialOffset - (Platform.OS === "ios" ? insets.top : 0) : undefined
        }
        contentInsetStartAdjustment={Platform.OS === "ios" ? insets.top : 0}
        contentContainerStyle={{
          paddingBottom:
            Math.max(insets.bottom, workspace.bottomClearance) -
            (Platform.OS === "ios" ? insets.bottom : 0),
        }}
        onScroll={(event) => {
          workspace.recordScrollOffset(
            "pullRequests",
            Math.max(
              0,
              event.nativeEvent.contentOffset.y + (Platform.OS === "ios" ? insets.top : 0),
            ),
          );
        }}
        keyboardDismissMode="on-drag"
        keyboardShouldPersistTaps="handled"
        renderItem={renderPullRequest}
        ListHeaderComponent={
          <>
            <PullRequestListFilters
              sidebar={sidebar}
              environments={environments.map((item) => ({
                id: String(item.environmentId),
                label: item.environmentLabel,
              }))}
              environmentId={environmentId}
              onEnvironmentChange={listControls.setEnvironmentId}
              value={{
                ...controls,
                filters: pullRequestMenuFilters(
                  parsePullRequestQuery(typedQuery).filters,
                  controls.filters,
                ),
              }}
              onChange={(next) => {
                const update = applyPullRequestFilterChange(
                  typedQuery,
                  controls.filters,
                  next.filters,
                );
                listControls.setControls(environmentId, { ...next, filters: update.filters });
                if (update.query !== typedQuery)
                  workspace.dispatch({ type: "query", tab: "pullRequests", query: update.query });
                void listRef.current?.scrollToOffset({
                  offset: Platform.OS === "ios" ? -insets.top : 0,
                  animated: false,
                });
              }}
              authors={
                knownFacets.environmentId === environmentId ? knownFacets.authors : facets.authors
              }
              labels={
                knownFacets.environmentId === environmentId ? knownFacets.labels : facets.labels
              }
              labelColors={labelColors}
              projects={projects}
              onSearch={(kind) =>
                navigation.navigate("PullRequestFilterSearch", {
                  kind,
                  environmentId,
                  environmentIds: targets.map((target) => String(target.environmentId)),
                  suggestions:
                    knownFacets.environmentId === environmentId ? knownFacets[kind] : facets[kind],
                  labelColors,
                })
              }
              savedViewsMenu={
                <PullRequestSavedViewsMenu
                  scope={{
                    environmentId,
                    controls,
                    query: tab.searchMode === "resting" ? "" : tab.query,
                  }}
                  onApply={async (view) => {
                    await listControls.applyView(view);
                    workspace.dispatch(
                      view.query.trim()
                        ? { type: "search", tab: "pullRequests" }
                        : { type: "cancel", tab: "pullRequests", scrollToTop: true },
                    );
                    workspace.dispatch({
                      type: "query",
                      tab: "pullRequests",
                      query: view.query.trim(),
                    });
                    void listRef.current?.scrollToOffset({
                      offset: Platform.OS === "ios" ? -insets.top : 0,
                      animated: false,
                    });
                  }}
                />
              }
            />
            {result.data?.errors.length ? (
              <PullRequestListErrors
                key={JSON.stringify(targets)}
                messages={pullRequestListErrorMessages(result.data.errors, environmentLabels)}
              />
            ) : null}
          </>
        }
        ListFooterComponent={
          result.loadingMore ? (
            <View className="items-center py-5">
              <AppActivityIndicator
                colorClassName="accent-icon"
                accessibilityLabel={gt("Loading more pull requests")}
              />
            </View>
          ) : result.loadMoreError ? (
            <View className="items-center gap-2 px-8 py-4">
              <Text className="text-xs text-foreground-muted">{result.loadMoreError}</Text>
              <Button
                label={gt("Try again")}
                accessibilityLabel={gt("Retry loading more pull requests")}
                onPress={() => void result.loadMore(true)}
              />
            </View>
          ) : result.hasMore ? (
            // A filtered page can be too short to scroll, which leaves nothing to reach the end of.
            <View className="items-center py-4">
              <Button
                label={gt("Load more")}
                accessibilityLabel={gt("Load more pull requests")}
                onPress={() => void result.loadMore()}
              />
            </View>
          ) : undefined
        }
        ListEmptyComponent={(() => {
          if (result.isPending || targets.some((target) => target.cacheOnly && environments.some(
            (item) => item.environmentId === target.environmentId &&
              (item.connectionState === "connecting" || item.connectionState === "reconnecting" ||
                item.connectionState === "connected"),
          ))) {
            return (
              <View className="items-center py-12">
                <AppActivityIndicator colorClassName="accent-icon" />
              </View>
            );
          }
          const emptyError =
            result.error ??
            (result.data.errors.length > 0
              ? pullRequestListErrorMessages(result.data.errors, environmentLabels).join("\n")
              : null);
          const noRepository =
            emptyError === null &&
            !query &&
            (result.data.loadedSourceCount ?? 0) > 0 &&
            result.data.hasProviders === false;
          return (
            <View className="px-8 py-12">
              <EmptyState
                title={
                  emptyError
                    ? "Couldn't load pull requests"
                    : targets.length && connectedTargets.length === 0
                      ? "Environment offline"
                      : targets.length
                        ? noRepository
                          ? controls.projectId
                            ? "Pull requests are unavailable for this project."
                            : "No repositories found"
                          : query
                            ? "No results"
                            : "No matching pull requests"
                        : "Connect an environment"
                }
                detail={
                  emptyError ??
                  (targets.length && connectedTargets.length === 0
                    ? "Reconnect to load pull requests that aren't saved on this device."
                    : targets.length
                      ? noRepository
                        ? controls.projectId
                          ? "No supported Git remote found for this project."
                          : "None of the selected environments' projects have a supported Git repository."
                        : "Pull requests from the selected environments' projects appear here."
                      : "Add an environment in Settings to browse its pull requests.")
                }
                variant="plain"
              />
            </View>
          );
        })()}
      />
    </View>
  );
}
