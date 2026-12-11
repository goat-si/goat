// GOAT 2 (goat2_worktree_projects): what the thread list's project filter adds to GOAT 1's rows
// (homeProjectFilterOptions). GOAT 1 shows one row per repository and labels the Scratch group "No project"
// (packages/client-runtime/src/state/projectGrouping.ts:423-449 @ 916b5ccc1b2), and names the machines a project row
// spans (apps/web/src/components/ProjectEnvironmentBadge.tsx:12-23, "On <machines>"). On the phone a hub host relays
// other machines' projects inside its own environment (shellMethod.ts: goat2-folder:remote:<node>:... and
// goat2-remote:<node>:...), so the machine is read from the project id before the environment's label.
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";

import type { HomeListFilterMenuProject } from "./home-list-filter-menu";
import type { HomeProjectScope } from "./homeThreadList";

const REMOTE_PROJECT_PREFIXES = ["goat2-folder:remote:", "goat2-remote:"] as const;

/** The machine a relayed project lives on (its node id), or null for the environment's own project. */
export function remoteProjectNode(projectId: string): string | null {
  for (const prefix of REMOTE_PROJECT_PREFIXES) {
    if (!projectId.startsWith(prefix)) continue;
    const end = projectId.indexOf(":", prefix.length);
    if (end <= prefix.length) return null;
    try {
      return decodeURIComponent(projectId.slice(prefix.length, end));
    } catch {
      return null;
    }
  }
  return null;
}

/** The names relayed machines go by, from the threads that carry them. */
export function remoteMachineNames(
  threads: ReadonlyArray<Pick<EnvironmentThreadShell, "source">>,
): ReadonlyMap<string, string> {
  const names = new Map<string, string>();
  for (const thread of threads) {
    const machine = (thread.source as { readonly remoteMachine?: { nodeId: string; name: string } })
      .remoteMachine;
    if (machine?.name?.trim()) names.set(machine.nodeId, machine.name.trim());
  }
  return names;
}

/**
 * The filter rows with GOAT 1's Scratch flag and, for a row that spans several machines or shares its name with
 * another row, the machines it is on.
 */
export function labelProjectFilterOptions(input: {
  readonly options: ReadonlyArray<HomeListFilterMenuProject>;
  readonly scopes: ReadonlyArray<HomeProjectScope>;
  readonly environmentLabels: ReadonlyMap<string, string>;
  readonly remoteMachineNames: ReadonlyMap<string, string>;
}): HomeListFilterMenuProject[] {
  const scopeByKey = new Map(input.scopes.map((scope) => [scope.key, scope] as const));
  const titleCount = new Map<string, number>();
  for (const option of input.options) {
    const title = option.label.trim().toLowerCase();
    titleCount.set(title, (titleCount.get(title) ?? 0) + 1);
  }
  return input.options.map((option) => {
    const scope = scopeByKey.get(option.key);
    if (!scope) return option;
    if (scope.representative.isScratch === true) return { ...option, scratch: true };
    const machines = [
      ...new Set(
        scope.projectRefs.flatMap((ref) => {
          const node = remoteProjectNode(ref.projectId);
          const label =
            node !== null
              ? (input.remoteMachineNames.get(node) ?? node)
              : input.environmentLabels.get(ref.environmentId);
          return label?.trim() ? [label.trim()] : [];
        }),
      ),
    ];
    const shared = (titleCount.get(option.label.trim().toLowerCase()) ?? 0) > 1;
    return machines.length > 1 || (shared && machines.length > 0)
      ? { ...option, machines: machines.join(", ") }
      : option;
  });
}
