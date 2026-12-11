// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/ProjectFavicon.tsx @916b5cc. GOAT 2 has no favicon service, so every project draws v1's own fallback: its ProjectMonogram with the letters and colour deriveProjectIdentity gives (owner 2026-11-29: project icon = v1 ProjectFavicon/ProjectMonogram fallback). A project's chosen monogram icon is kept.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ComponentType } from "react";
import type { EnvironmentId, OrchestrationProjectShell } from "@goat2/contracts";
import { deriveProjectIdentity } from "../../projectIdentity";
import { ProjectMonogram } from "../../components/ProjectMonogram";

/** The project shell fields the favicon draws from, and the environment that holds the project. */
export type ProjectFaviconProject = Pick<OrchestrationProjectShell, "workspaceRoot" | "title" | "faviconPath" | "projectIcon"> & {
  readonly environmentId: EnvironmentId;
};

export function ProjectFavicon(input: {
  project: ProjectFaviconProject;
  className?: string | undefined;
  fallbackIcon?: ComponentType<{ className?: string }>;
}) {
  const icon = input.project.projectIcon;
  if (icon?.kind === "monogram") {
    return <ProjectMonogram text={icon.text} color={icon.color} className={input.className} />;
  }
  const identity = deriveProjectIdentity(input.project.title);
  return <ProjectMonogram text={identity.monogram} color={identity.color} className={input.className} />;
}
