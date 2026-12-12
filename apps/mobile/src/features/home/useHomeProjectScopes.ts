import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";

import { useQuietThreadShells } from "../../state/entities";
import { useMobileProjectGroupingSettings } from "../../state/project-grouping";
import { buildHomeProjectScopes, sortHomeProjectScopes, type HomeProjectScope } from "./homeThreadList";

/**
 * Projects grouped and sorted as Home shows them, read only while `enabled`; otherwise empty, so thread updates do not
 * re-render the caller. New thread's flow enables it while its draft runs or while Choose project is open before any
 * draft exists (#5610).
 */
export function useHomeProjectScopes(
  projects: ReadonlyArray<EnvironmentProject>,
  enabled: boolean,
): ReadonlyArray<HomeProjectScope> {
  const threads = useQuietThreadShells(enabled);
  const groupingSettings = useMobileProjectGroupingSettings();
  return enabled
    ? sortHomeProjectScopes({
        scopes: buildHomeProjectScopes({
          projects,
          environmentId: null,
          projectGroupingMode: groupingSettings.sidebarProjectGroupingMode,
        }),
        threads,
        pendingTasks: [],
        projectSortOrder: "updated_at",
      })
    : [];
}
