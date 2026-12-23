// Project names by id from the host's projects feed, for rows that name a project override (device settings, Fleet).
import { useEffect, useState } from "react";
import type { Project } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "./HostProvider.tsx";

/** The host's project titles by project id; empty with no host or before its projects feed answers. */
export function useProjectTitles(): Readonly<Record<string, string>> {
  const client = useOptionalHostClient();
  const [projects, setProjects] = useState<ReadonlyArray<Project>>([]);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to the host's projects feed for override row names
  useEffect(() => (client ? client.watchProjects((feed) => setProjects(feed.projects)) : undefined), [client]);
  return Object.fromEntries(projects.map((project) => [project.id, project.title]));
}
