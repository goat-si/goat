import type { EnvironmentId, ProjectId } from "@goat2/contracts";
import { pullRequestFilterProjects as filterProjects } from "@goat2/client/pull-request-project-filter";

// Moved to @goat2/client (Cut 3D); this keeps v1's branded ids so callers' project types stay as they were.
interface FilterProject {
  readonly id: ProjectId;
  readonly environmentId: EnvironmentId;
  readonly repositoryIdentity?: { readonly canonicalKey?: string | undefined } | null | undefined;
  readonly title: string;
  readonly workspaceRoot: string;
}

export function pullRequestFilterProjects<Project extends FilterProject>(
  projects: ReadonlyArray<Project>,
  environmentLabels: ReadonlyMap<EnvironmentId, string>,
  selectedProject?: Pick<FilterProject, "id" | "environmentId">,
) {
  return filterProjects(projects, environmentLabels, selectedProject);
}
