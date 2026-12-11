// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/ProjectFavicon.tsx @916b5cc. GOAT 2 project
// logo (owner 2026-12-11, retiring the coloured T3 monogram fallback): a project draws the icon a person chose (monogram
// or emoji), else its repository's own logo (assets/projectLogo.ts through the host's workspace asset rules), else a
// neutral monochrome folder. A coloured monogram of the title is never generated.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, type ComponentType } from "react";
import type { AssetResource, EnvironmentId, OrchestrationProjectShell } from "@goat2/contracts";
import { useAssetUrlState } from "../assets/assetUrls.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cn } from "../lib/utils.ts";
import { projectIconColorClassName } from "../projectIconColors";
import { LucideSymbolGlyph } from "../settings/projects/ProjectIconBadge.tsx";
import { ProjectMonogram } from "./ProjectMonogram";
import { FolderIcon } from "./solar";

/** The project shell fields the favicon draws from, and the environment that holds the project. */
export type ProjectFaviconProject = Pick<OrchestrationProjectShell, "workspaceRoot" | "title" | "faviconPath" | "projectIcon"> & {
  readonly environmentId: EnvironmentId;
};

type ProjectFaviconResource = Extract<AssetResource, { readonly _tag: "project-favicon" }>;

/** The logo lookup for a project of this machine; another machine's project keeps the folder (its files are there). */
export function projectLogoResource(project: ProjectFaviconProject): ProjectFaviconResource | null {
  const cwd = project.workspaceRoot?.trim();
  if (project.environmentId !== GOAT2_ENVIRONMENT_ID || !cwd) return null;
  const path = project.faviconPath?.trim();
  return { _tag: "project-favicon", cwd, ...(path ? { path: path as ProjectFaviconResource["path"] } : {}) };
}

export function ProjectFavicon(input: {
  project: ProjectFaviconProject;
  className?: string | undefined;
  fallbackIcon?: ComponentType<{ className?: string }>;
}) {
  const icon = input.project.projectIcon;
  if (icon?.kind === "monogram") {
    return <ProjectMonogram text={icon.text} color={icon.color} className={input.className} />;
  }
  if (icon?.kind === "emoji" && icon.emoji.trim()) {
    return (
      <span
        aria-hidden="true"
        data-project-icon="emoji"
        className={cn("inline-flex size-4 shrink-0 items-center justify-center text-[0.8em] leading-none", input.className)}
      >
        {icon.emoji}
      </span>
    );
  }
  if (icon?.kind === "lucide") {
    // A symbol the person chose in Settings › Projects, in the colour they chose (GOAT 1 ProjectFavicon drew it too).
    return (
      <span
        aria-hidden="true"
        data-project-icon="symbol"
        className={cn("inline-flex size-4 shrink-0 items-center justify-center [&>svg]:size-full", projectIconColorClassName(icon.color), input.className)}
      >
        <LucideSymbolGlyph name={icon.name} color="currentColor" />
      </span>
    );
  }
  return <ProjectLogo project={input.project} className={input.className} fallbackIcon={input.fallbackIcon} />;
}

function ProjectLogo(props: {
  readonly project: ProjectFaviconProject;
  readonly className?: string | undefined;
  readonly fallbackIcon?: ComponentType<{ className?: string }> | undefined;
}) {
  const resource = projectLogoResource(props.project);
  const logo = useAssetUrlState(resource ? GOAT2_ENVIRONMENT_ID : null, resource);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const src = logo._tag === "Success" && logo.url !== failedSrc ? logo.url : null;
  if (src === null) {
    const Fallback = props.fallbackIcon ?? FolderIcon;
    return (
      <span aria-hidden="true" data-project-icon="folder" className={cn("inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground", props.className)}>
        <Fallback className="size-full" />
      </span>
    );
  }
  return (
    <img
      src={src}
      alt=""
      aria-hidden="true"
      decoding="async"
      draggable={false}
      data-project-icon="logo"
      className={cn("size-4 shrink-0 rounded-[4px] object-contain", props.className)}
      onError={() => setFailedSrc(src)}
    />
  );
}
