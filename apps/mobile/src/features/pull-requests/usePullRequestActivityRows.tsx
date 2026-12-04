import { byTimestamp } from "../../lib/time";
import { isUnknownRequestTagError } from "@goat/client-runtime/hub-nodes";
import { useNavigation } from "@react-navigation/native";
import { AppText as Text } from "../../components/ui/AppText";
import { useEnvironmentQuery } from "../../state/query";
import { useSafeGT } from "../../i18n/safeGT";
import { composerPullRequests } from "../../state/pull-requests";
import { filterPullRequestActivity, type ActivityFilter } from "./pullRequestActivityFilter";
import { activityLinkTarget } from "./pullRequestLinkNavigation";
import { pullRequestTimelineRows } from "./PullRequestTimeline";
import { pullRequestTarget as requestTarget, type PullRequestParams } from "./usePullRequestDiff";
import { usePullRequestPermissions } from "./usePullRequestPermissions";

export function usePullRequestActivityRows(params: PullRequestParams, filter: ActivityFilter) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const result = useEnvironmentQuery(composerPullRequests.activity(requestTarget(params)));
  const detail = useEnvironmentQuery(composerPullRequests.detail(requestTarget(params)));
  // A host without this read (GOAT 2) answers with an unknown method; nothing will load.
  const unavailable = isUnknownRequestTagError(result.cause, "pullRequests.activity");
  const permissions = usePullRequestPermissions(params, detail.data);
  const filtered = result.data ? filterPullRequestActivity(result.data, filter) : null;
  const rows = (() => {
    if (!filtered) return [];
    const rows = pullRequestTimelineRows(filtered.activity, params, navigation, {
      permissions,
      onChanged: result.refresh,
    });
    if (filter.newestFirst) {
      const notice = rows.at(-1)?.key === "truncated" ? rows.pop() : undefined;
      rows.sort(byTimestamp(true));
      if (notice) rows.push(notice);
    }
    if (!rows.length)
      rows.push({
        key: "empty",
        date: "",
        content: (
          <Text className="py-6 text-sm text-foreground-muted">
            No activity matches these filters.
          </Text>
        ),
      });
    return rows;
  })();
  return {
    rows,
    ...activityLinkTarget(params.navigationUrl, result.data),
    hiddenCount: filtered?.hiddenCount ?? 0,
    pending: !unavailable && result.isPending && !result.data,
    error: unavailable ? null : result.error,
    unavailable: unavailable ? gt("Activity isn't available on this host.") : null,
  };
}
