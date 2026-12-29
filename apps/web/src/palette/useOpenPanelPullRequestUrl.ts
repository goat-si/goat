// Only undefined lets the palette fall back to the thread's PR. Return null when a PR tab is active
// but its URL is unavailable.
import { projectChangeRequestUrl } from "@goat2/client/runtime/changeRequestLinks";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { EnvironmentId, ProjectId, type ScopedThreadRef } from "@goat2/contracts";
import { useProject } from "../state/entities";
import { useSharedPullRequestSummary } from "../state/pullRequests";
import { pullRequestTabReference } from "../components/pullRequestTabReference";
import { selectActiveRightPanelSurface, useRightPanelStore } from "../rightPanelStore";

const DEFAULT_FORGE_HOST = "github.com";

export function useOpenPanelPullRequestUrl(
  threadRef: ScopedThreadRef | null,
): string | null | undefined {
  const surface = useRightPanelStore((state) =>
    selectActiveRightPanelSurface(state.byThreadKey, threadRef),
  );
  const prSurface = surface?.kind === "pull-request" ? surface : null;
  const environmentId = prSurface?.environmentId
    ? EnvironmentId.make(prSurface.environmentId)
    : (threadRef?.environmentId ?? null);
  const project = useProject(
    prSurface !== null && environmentId !== null
      ? scopeProjectRef(environmentId, ProjectId.make(prSurface.projectId))
      : null,
  );
  const sharedSummary = useSharedPullRequestSummary(
    environmentId,
    prSurface === null ? null : pullRequestTabReference(prSurface),
  );

  if (prSurface === null) return undefined;
  if (sharedSummary?.url) return sharedSummary.url;
  if (typeof prSurface.url === "string" && prSurface.url.trim().length > 0) {
    return prSurface.url;
  }
  const fromProject = projectChangeRequestUrl(
    project?.repositoryIdentity,
    prSurface.repository,
    prSurface.number,
  );
  if (fromProject !== null) return fromProject;

  const host = prSurface.host ?? DEFAULT_FORGE_HOST;
  const fromHost = sourceControlClients.findByPublicHost(host)?.changeRequestUrl({
    host,
    repository: prSurface.repository,
    number: prSurface.number,
  });
  return fromHost ?? null;
}
