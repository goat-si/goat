import type { ArtifactRecord } from "@goat2/contracts-rs";
import { matchesArtifactQuery } from "./artifactGroups.ts";

export interface ArtifactFilters {
  readonly query: string;
  readonly kind: string;
  readonly project: string;
  readonly starred: boolean;
  readonly sort: "updated" | "created" | "title" | "kind";
}

export function filterArtifacts(artifacts: readonly ArtifactRecord[], filters: ArtifactFilters): readonly ArtifactRecord[] {
  return artifacts.filter((artifact) => matchesArtifactQuery(artifact, filters.query)
    && (!filters.kind || artifact.kind === filters.kind)
    && (!filters.project || artifact.projectId === filters.project)
    && (!filters.starred || artifact.starred === true))
    .sort((a, b) => {
      const primary = filters.sort === "updated" ? b.updatedAtMs - a.updatedAtMs
        : filters.sort === "created" ? b.createdAtMs - a.createdAtMs
          : filters.sort === "kind" ? a.kind.localeCompare(b.kind)
            : a.title.localeCompare(b.title);
      return primary || a.title.localeCompare(b.title) || a.artifactId.localeCompare(b.artifactId);
    });
}
