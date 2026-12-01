// Seam (G20; wired to GOAT 2 rightPanelStore & pullRequests): replaces v1 apps/web/src/hooks/useOpenPanelPullRequestUrl.ts @916b5ccc1b2.
// Returns:
// - `undefined` when no PR detail tab is active in the thread's right panel (allowing Command Palette to fall back to thread/linked PR reference)
// - `string` (PR URL) when a PR detail tab is active and its URL is known or constructible
// - `null` when a PR detail tab is active but its URL is not yet available
import { projectChangeRequestUrl } from "@goat/client-runtime/change-request-links";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import { EnvironmentId, ProjectId, type ScopedThreadRef } from "@goat/contracts";
import { useProject } from "../state/entities";
import { useSharedPullRequestSummary } from "../state/pullRequests";
import { pullRequestTabReference } from "../../components/pullRequestTabReference";
import { selectActiveRightPanelSurface, useRightPanelStore } from "../../rightPanelStore";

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
