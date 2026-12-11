import {
  hostReviewerQuery,
  reviewerCandidateView,
  type ReviewerTruncation,
} from "@goat2/client/pull-request-reviewers";
import { SheetHeader } from "../../components/ui/SheetHeader";
import { AsyncResult } from "effect/reactivity";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { usePullRequestConnected } from "./usePullRequestConnected";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";
import type { PullRequestReviewerCandidate } from "@goat2/contracts";
import { memo, useEffect, useRef, useState } from "react";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { Platform, Pressable, ScrollView, View, type ScrollViewProps } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { NativeScrollViewMarker as ScrollViewMarker } from "../../native/NativeScrollViewMarker";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { Button } from "../../components/ui/Button";
import { SymbolView } from "../../components/ui/AppSymbol";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { useNativeLayoutMetrics } from "../../native/native-layout-metrics";
import { composerPullRequests } from "../../state/pull-requests";
import { useEnvironmentQuery } from "../../state/query";
import { useDebouncedValue } from "../../state/queries";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  createNativeMailSearchToolbarItem,
  NATIVE_MAIL_SEARCH_TOOLBAR_SUPPORTED,
} from "../layout/native-mail-search-toolbar";
import { PullRequestAvatar } from "./PullRequestPresentation";
import { pullRequestTarget, type PullRequestParams } from "./usePullRequestDiff";
import { type SafeGTFn, useSafeGT } from "../../i18n/safeGT";

function ReviewerScrollView(props: ScrollViewProps) {
  return (
    <ScrollViewMarker style={{ flex: 1 }}>
      <ScrollView {...props} contentInsetAdjustmentBehavior="automatic" />
    </ScrollViewMarker>
  );
}

function truncationLabel(
  gt: SafeGTFn,
  truncation: ReviewerTruncation,
  error: string | null,
): string {
  switch (truncation) {
    case "unsearchable":
      return gt(
        "The provider has more reviewers than it returned. Find additional reviewers on the provider.",
      );
    case "searchable":
      return gt("The provider has more reviewers than are listed here. Search to find them.");
    case "search-failed":
      return error
        ? gt("Only listed reviewers are matched: the provider search failed. {error}", { error })
        : gt("Only listed reviewers are matched: the provider search failed.");
    case "search-truncated":
      return gt("More reviewers match than the provider returned. Keep typing to narrow it down.");
  }
}

const ReviewerRow = memo(function ReviewerRow({
  item,
  onPress,
  allowed,
  pending,
  gt,
}: {
  item: PullRequestReviewerCandidate;
  onPress: (item: PullRequestReviewerCandidate) => void;
  allowed: boolean | undefined;
  pending: string | null;
  gt: SafeGTFn;
}) {
  const id = `${item.kind}:${item.id}`;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={
        item.isRequested
          ? item.kind === "team"
            ? gt("Remove review request from team {login}", { login: item.login })
            : gt("Remove review request from {login}", { login: item.login })
          : item.kind === "team"
            ? gt("Request review from team {login}", { login: item.login })
            : gt("Request review from {login}", { login: item.login })
      }
      accessibilityState={{ disabled: !allowed || pending !== null }}
      disabled={!allowed || pending !== null}
      onPress={() => onPress(item)}
      className="min-h-16 flex-row items-center gap-3 border-b border-border-subtle px-4 py-3 active:opacity-70"
    >
      <PullRequestAvatar actor={item} size={32} />
      <View className="min-w-0 flex-1 gap-0.5">
        <Text className="text-sm font-goat-medium" numberOfLines={1}>
          {item.name || item.login}
        </Text>
        <Text className="text-xs text-foreground-muted" numberOfLines={1}>
          {item.kind === "team" ? gt("{login} · Team", { login: item.login }) : item.login}
        </Text>
      </View>
      {pending === id ? (
        <AppActivityIndicator />
      ) : item.isRequested ? (
        <View className="flex-row items-center gap-1.5">
          <Text className="text-xs text-foreground-muted">{gt("Requested")}</Text>
          <SymbolView name="checkmark" size={14} tintColorClassName="accent-icon" />
        </View>
      ) : (
        <SymbolView name="plus" size={16} tintColorClassName="accent-icon-muted" />
      )}
    </Pressable>
  );
});

export function PullRequestReviewersScreen({ route }: StaticScreenProps<PullRequestParams>) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const listRef = useRef<LegendListRef>(null);
  const nativeMetrics = useNativeLayoutMetrics();
  const integratedSearch =
    NATIVE_MAIL_SEARCH_TOOLBAR_SUPPORTED &&
    (!nativeMetrics || nativeMetrics.verticalBarEdge === "none");
  const target = pullRequestTarget(route.params);
  const detail = useEnvironmentQuery(composerPullRequests.detail(target));
  const pr = detail.data;
  const { singular } = sourceControlClients.get(
    (pr ?? route.params.initialSummary)?.provider,
  ).changeRequest;
  const canWrite = useAtomValue(
    composerPullRequests.requestReviewers.permissionAtom(target.environmentId),
  );
  const connected = usePullRequestConnected(route.params.environmentId);
  const allowed =
    connected &&
    canWrite &&
    pr?.state === "open" &&
    pr.capabilities.reviewers.request &&
    pr.viewerPermissions.requestReviewers;
  const result = useEnvironmentQuery(
    pr?.capabilities.reviewers.listCandidates
      ? composerPullRequests.reviewerCandidates(target)
      : null,
  );
  const request = useAtomCommand(composerPullRequests.requestReviewers, { reportFailure: false });
  const [query, setQuery] = useState("");
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const debouncedQuery = useDebouncedValue(query.trim(), 250);
  const searchInput = {
    loaded: result.data,
    searchable: pr?.capabilities.reviewers.searchCandidates === true,
    query,
    debouncedQuery,
  };
  const hostQuery = hostReviewerQuery(searchInput);
  const searchResult = useEnvironmentQuery(
    hostQuery !== null
      ? composerPullRequests.reviewerSearch({
          ...target,
          input: { ...target.input, query: hostQuery },
        })
      : null,
  );
  const view = reviewerCandidateView({
    ...searchInput,
    search: searchResult,
  });
  const candidates = [...view.candidates].sort(
    (a, b) => Number(b.isRequested) - Number(a.isRequested) || a.login.localeCompare(b.login),
  );
  const queryError = result.error ?? view.searchError;
  useEffect(() => {
    if (candidates.length === 0) return;
    void listRef.current?.scrollToOffset({
      offset: Platform.OS === "ios" ? -insets.top : 0,
      animated: false,
    });
  }, [candidates, insets.top]);
  const update = async (
    candidate: Pick<PullRequestReviewerCandidate, "id" | "kind" | "isRequested">,
  ) => {
    if (!allowed || inFlight.current) return;
    inFlight.current = true;
    setPending(`${candidate.kind}:${candidate.id}`);
    setError(null);
    const response = await request({
      ...target,
      input: {
        ...target.input,
        reviewers: [{ id: candidate.id, kind: candidate.kind }],
        requested: !candidate.isRequested,
      },
    });
    inFlight.current = false;
    setPending(null);
    if (AsyncResult.isFailure(response)) {
      const cause = squashAtomCommandFailure(response);
      setError(
        cause instanceof Error
          ? cause.message
          : gt("Couldn't update this review request. Try again."),
      );
      return;
    }
    if (hostQuery !== null) searchResult.refresh();
    if (!pr?.capabilities.reviewers.listCandidates) {
      setQuery("");
      detail.refresh();
    }
  };
  const listCandidates = pr?.capabilities.reviewers.listCandidates === true;
  const searchOptions = {
    placeholder: gt("Search reviewers"),
    autoCapitalize: "none" as const,
    onChangeText: (event: { nativeEvent: { text: string } }) => setQuery(event.nativeEvent.text),
    onCancelButtonPress: () => setQuery(""),
    hideNavigationBar: false,
    hideWhenScrolling: false,
    obscureBackground: false,
    allowToolbarIntegration: integratedSearch,
    placement: integratedSearch ? ("automatic" as const) : ("stacked" as const),
  };
  return (
    <View className="flex-1 bg-sheet">
      <SheetHeader
        title={gt("Request review")}
        subtitle={`#${route.params.number} · ${route.params.repository}`}
        onClose={() => navigation.goBack()}
        accessibilityLabel={gt("Close request review")}
      />
      <NativeStackScreenOptions
        options={{
          headerSearchBarOptions: listCandidates ? searchOptions : undefined,
          unstable_headerToolbarItems: () =>
            listCandidates && integratedSearch
              ? [
                  createNativeMailSearchToolbarItem({
                    placeholder: gt("Search reviewers"),
                    onSearchTextChange: setQuery,
                    showsSearchDismissButton: true,
                    searchTextChangeId: "pr-reviewer-search",
                  }),
                ]
              : [],
        }}
      />
      {listCandidates ? (
        <LegendList
          recycleItems
          estimatedItemSize={64} // Reviewer rows have a 64-point minimum.
          contentInsetStartAdjustment={Platform.OS === "ios" ? insets.top : 0}
          extraData={{ allowed, pending, gt }}
          ref={listRef}
          data={candidates}
          keyExtractor={(candidate) => `${candidate.kind}:${candidate.id}`}
          renderScrollComponent={
            Platform.OS === "ios" ? (props) => <ReviewerScrollView {...props} /> : undefined
          }
          contentInsetAdjustmentBehavior="never"
          automaticallyAdjustKeyboardInsets
          keyboardDismissMode="on-drag"
          keyboardShouldPersistTaps="handled"
          contentContainerStyle={{ paddingBottom: 24 }}
          ListHeaderComponent={
            <View className="gap-3 px-4 py-4">
              <Text className="text-xs text-foreground-muted">
                {gt(
                  "Tap someone to request a review. Tap a requested reviewer to remove the request.",
                )}
              </Text>
              {Platform.OS === "android" ? (
                <TextInput
                  accessibilityLabel={gt("Search reviewers")}
                  placeholder={gt("Search reviewers")}
                  placeholderTextColorClassName="accent-foreground-muted"
                  value={query}
                  onChangeText={setQuery}
                  autoCapitalize="none"
                  className="min-h-11 rounded-xl bg-grouped-card px-3 text-sm"
                />
              ) : null}
              {!allowed ? (
                <Text className="text-xs text-foreground-muted">
                  {gt("Requesting reviews requires write access and an open {singular}.", {
                    singular,
                  })}
                </Text>
              ) : null}
              {error ? (
                <Text selectable className="text-sm text-danger-foreground">
                  {error}
                </Text>
              ) : null}
            </View>
          }
          renderItem={({ item }) => (
            <ReviewerRow item={item} onPress={update} allowed={allowed} pending={pending} gt={gt} />
          )}
          ListEmptyComponent={
            (result.isPending && !result.data) || view.searchPending ? (
              <AppActivityIndicator className="my-8" />
            ) : (
              <View className="px-4 py-6">
                <EmptyState
                  title={
                    queryError
                      ? gt("Couldn't load reviewers")
                      : query.trim()
                        ? gt("No matching reviewers")
                        : gt("No reviewers available")
                  }
                  detail={
                    queryError ?? gt("Search people and teams with access to this repository.")
                  }
                  variant="plain"
                />
                {queryError ? (
                  <Button
                    label={gt("Retry")}
                    onPress={result.error ? result.refresh : searchResult.refresh}
                  />
                ) : null}
              </View>
            )
          }
          ListFooterComponent={
            view.truncation ? (
              <Text className="px-4 py-4 text-xs text-foreground-muted">
                {truncationLabel(gt, view.truncation, view.searchError)}
              </Text>
            ) : undefined
          }
        />
      ) : (
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          automaticallyAdjustKeyboardInsets
          keyboardShouldPersistTaps="handled"
          contentContainerStyle={{ padding: 16, gap: 16 }}
        >
          {!pr ? (
            detail.isPending ? (
              <AppActivityIndicator />
            ) : (
              <Text className="text-danger-foreground">
                {detail.error ?? gt("Couldn't load this {singular}.", { singular })}
              </Text>
            )
          ) : (
            <>
              <Text className="text-sm text-foreground-muted">
                {gt("This provider accepts a reviewer ID but cannot list candidates.")}
              </Text>
              <TextInput
                accessibilityLabel={gt("Reviewer ID")}
                placeholder={gt("Reviewer login or ID")}
                placeholderTextColorClassName="accent-foreground-muted"
                value={query}
                onChangeText={setQuery}
                autoCapitalize="none"
                autoCorrect={false}
                className="min-h-12 rounded-xl bg-grouped-card px-3 text-base"
              />
              <Button
                label={gt("Request review")}
                fullWidth
                disabled={!allowed || !query.trim() || pending !== null}
                onPress={() => void update({ id: query.trim(), kind: "user", isRequested: false })}
              />
              <Button
                label={gt("Remove review request")}
                fullWidth
                tone="text"
                disabled={!allowed || !query.trim() || pending !== null}
                onPress={() => void update({ id: query.trim(), kind: "user", isRequested: true })}
              />
              {error ? (
                <Text selectable className="text-danger-foreground">
                  {error}
                </Text>
              ) : null}
            </>
          )}
        </ScrollView>
      )}
    </View>
  );
}
