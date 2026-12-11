import { useNavigation, useRoute, StackActions } from "@react-navigation/native";
import { nativePullRequestDestination } from "../lib/pullRequestNavigation";
import { useCallback } from "react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useProjects, useThreadShell } from "../state/entities";
import { tryOpenWebLink } from "../lib/openExternalUrl";
import { tryOpenEnvironmentUrl } from "../lib/openEnvironmentUrl";
import { appAtomRegistry } from "../state/atom-registry";
import { environmentServerConfigsAtom } from "../state/server";
import { withKnownPullRequestSummary } from "../state/use-thread-pr";

let linkNavigationId = 0;
const nextLinkNavigationId = () => ++linkNavigationId;

type PullRequestContext = { readonly environmentId: string; readonly projectId: string; readonly threadId?: string };

// Avoid useRoute so layouts without route context can open any thread's pull requests.
export function useNavigateToPullRequest(options?: { readonly replace?: boolean }) {
  const navigation = useNavigation();
  const projects = useProjects();
  const replace = options?.replace;
  return useCallback(
    async (url: string, context: PullRequestContext | null, sourceEnvironmentId?: string) => {
      // Read at press time so a capability push does not hand every link a new handler.
      const serverConfigs = appAtomRegistry.get(environmentServerConfigsAtom);
      const destination = nativePullRequestDestination(
        url,
        context,
        projects,
        (environmentId) => serverConfigs.get(environmentId)?.environment.capabilities,
      );
      if (!destination) {
        const environmentId = sourceEnvironmentId ?? context?.environmentId;
        return environmentId
          ? tryOpenEnvironmentUrl(EnvironmentId.make(environmentId), url, "pull-request")
          : tryOpenWebLink(url, "pull-request");
      }
      const rawParams = { ...destination, ...(destination.navigationUrl ? { navigationId: nextLinkNavigationId() } : {}), ...(context?.threadId?.startsWith("goat2-remote:") ? { threadId: context.threadId } : {}) };
      const params = context?.threadId?.startsWith("goat2-remote:") ? rawParams : withKnownPullRequestSummary(rawParams);
      if (replace) navigation.dispatch(StackActions.replace("PullRequest", params));
      else navigation.dispatch(StackActions.push("PullRequest", params));
      return true;
    },
    [navigation, projects, replace],
  );
}

export function useOpenPullRequest(options?: {
  readonly replace?: boolean;
  readonly context?: PullRequestContext;
}) {
  const route = useRoute();
  const routeContext = route.params as
    | {
        environmentId?: string | string[];
        projectId?: string | string[];
        threadId?: string | string[];
      }
    | undefined;
  const first = (value: string | string[] | undefined) => {
    const text = Array.isArray(value) ? value[0] : value;
    return text?.trim() ? text : undefined;
  };
  const environmentId = options?.context?.environmentId ?? first(routeContext?.environmentId);
  const threadId = options?.context?.threadId ?? first(routeContext?.threadId);
  const thread = useThreadShell(
    environmentId && threadId
      ? { environmentId: EnvironmentId.make(environmentId), threadId: ThreadId.make(threadId) }
      : null,
  );
  const projectId =
    options?.context?.projectId ?? first(routeContext?.projectId) ?? thread?.projectId;
  const navigateToPullRequest = useNavigateToPullRequest({ replace: options?.replace });
  return useCallback(
    (url: string) =>
      navigateToPullRequest(
        url,
        environmentId && projectId
          ? { environmentId: String(environmentId), projectId: String(projectId), ...(threadId ? { threadId } : {}) }
          : null,
        environmentId,
      ),
    [environmentId, projectId, threadId, navigateToPullRequest],
  );
}
