import { stripManagedBareRepoSuffix } from "@goat2/client/runtime/goat2/folderPlacement";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { ScopedProjectRef } from "@goat2/contracts";

import { trailingRunStart, type LinearScanMeter } from "@goat2/client/linear-text";
import { scopedProjectKey } from "../../lib/scopedEntities";
import type { HomeProjectScope } from "../home/homeThreadList";
import { workspaceFolderName } from "./new-task-project-selection";

/**
 * One row of the phone's "Choose project" list. GOAT 1 groups checkouts by repository identity,
 * so one repository is one row however many machines and worktrees hold it (v1
 * apps/mobile/src/features/threads/NewTaskRouteScreen.tsx:186,507 at origin/dev). GOAT 2 hosts
 * report no repository identity yet and turn every folder a thread ran in into a project, so this
 * list folds those back: GOAT-managed worktrees join the project they were made from, and
 * checkouts with the same folder name on different machines are one project, the weaker signal
 * v1 itself uses when identity is unknown (resolveEnvironmentProjectMatch).
 */
export interface ProjectPickerRow {
  readonly key: string;
  readonly title: string;
  /** The checkouts a new thread can start in. GOAT-managed worktrees are never among them. */
  readonly scope: HomeProjectScope;
  readonly machines: ReadonlyArray<string>;
  readonly subtitle: string;
}

type ThreadWorktree = Pick<EnvironmentThreadShell, "environmentId" | "projectId" | "worktreePath">;

const SEPARATORS = "/\\";
const LINE_TERMINATORS = "\n\r\u2028\u2029";

/**
 * text.replace(/(.)[\\/]+$/, "$1") in one backward pass: drops the trailing separators but keeps the character
 * before them, which "." only matches when it is not a line terminator (otherwise the first separator stays).
 */
export function trimTrailingSeparatorsAfterChar(text: string, meter?: LinearScanMeter): string {
  const start = trailingRunStart(text, SEPARATORS, meter);
  if (start === text.length) return text;
  if (start > 0 && !LINE_TERMINATORS.includes(text.charAt(start - 1))) return text.slice(0, start);
  return text.length - start >= 2 ? text.slice(0, start + 1) : text;
}

const HOME_PREFIX =
  /^(?:\/Users\/[^/]+|\/home\/[^/]+|\/root|[A-Za-z]:[\\/]Users[\\/][^\\/]+)(?=[\\/]|$)/;

/** A workspace root as a person reads it: the home folder shown as "~". */
export function displayWorkspacePath(workspaceRoot: string): string {
  const trimmed = trimTrailingSeparatorsAfterChar(workspaceRoot.trim());
  if (trimmed === "~" || trimmed.startsWith("~/")) return trimmed;
  const home = HOME_PREFIX.exec(trimmed);
  return home ? "~" + trimmed.slice(home[0].length).replaceAll("\\", "/") : trimmed;
}

/**
 * The source folder name of a worktree in a GOAT data folder: the host makes them at
 * <data dir>/worktrees/<source folder>/<name> (goat2-host-worktree create.rs:851-872).
 */
export function managedWorktreeSourceFolder(workspaceRoot: string): string | null {
  const segments = workspaceRoot
    .trim()
    .split(/[\\/]+/)
    .filter(Boolean);
  const count = segments.length;
  if (count < 4 || segments[count - 3] !== "worktrees") return null;
  return segments.slice(0, count - 3).some((segment) => segment.startsWith(".goat"))
    ? stripManagedBareRepoSuffix(segments[count - 2]!)
    : null;
}

const folderKey = (project: Pick<EnvironmentProject, "environmentId" | "workspaceRoot">) =>
  project.environmentId + "\0" + displayWorkspacePath(project.workspaceRoot);

interface Cluster {
  readonly order: number;
  readonly bases: HomeProjectScope[];
  readonly attached: HomeProjectScope[];
}

export function buildProjectPickerRows(input: {
  /** Pickable scopes in display order (GOAT 1's buildHomeProjectScopes + pickableProjectGroups). */
  readonly scopes: ReadonlyArray<HomeProjectScope>;
  readonly threads: ReadonlyArray<ThreadWorktree>;
  readonly environmentLabels: ReadonlyMap<string, string>;
  /**
   * The machine a tap on the row starts on (getProjectScopeSelectionTarget); its name leads the
   * subtitle. The draft's machine switch reaches the other machines' folders by the same name
   * fallback (new-task-flow-provider.tsx selectEnvironment -> resolveEnvironmentProjectMatch).
   */
  readonly startsOn?: (scope: HomeProjectScope) => string;
}): ProjectPickerRow[] {
  // A worktree thread names both its worktree and the project it was made from.
  const worktreeSource = new Map<string, string>();
  for (const thread of input.threads) {
    const path = thread.worktreePath?.trim();
    if (path) {
      worktreeSource.set(
        folderKey({ environmentId: thread.environmentId, workspaceRoot: path }),
        scopedProjectKey(thread.environmentId, thread.projectId),
      );
    }
  }
  const isWorktree = (project: EnvironmentProject) =>
    worktreeSource.has(folderKey(project)) ||
    managedWorktreeSourceFolder(project.workspaceRoot) !== null;
  const scopeIndexByRef = new Map<string, number>();
  input.scopes.forEach((scope, index) => {
    for (const ref of scope.projectRefs) {
      scopeIndexByRef.set(scopedProjectKey(ref.environmentId, ref.projectId), index);
    }
  });

  // Scopes with a checkout of their own are the projects; the rest are worktrees to place.
  const nameOf = (scope: HomeProjectScope) => {
    const checkout = scope.projects.find((project) => !isWorktree(project))!;
    return (workspaceFolderName(checkout.workspaceRoot) ?? scope.title).toLowerCase();
  };
  const bases: number[] = [];
  const worktreeOnly: number[] = [];
  input.scopes.forEach((scope, index) =>
    (scope.projects.some((project) => !isWorktree(project)) ? bases : worktreeOnly).push(index),
  );

  // Same folder name on several machines, no known repository: one project, unless one machine
  // holds two different folders of that name (then a row could not say which one it starts in).
  const clusterOf = new Map<number, Cluster>();
  const byName = new Map<string, number[]>();
  for (const index of bases) {
    const scope = input.scopes[index]!;
    if (scope.representative.repositoryIdentity != null) {
      clusterOf.set(index, { order: index, bases: [scope], attached: [] });
      continue;
    }
    const name = nameOf(scope);
    byName.set(name, [...(byName.get(name) ?? []), index]);
  }
  const clusterByName = new Map<string, Cluster>();
  for (const [name, indexes] of byName) {
    const foldersByEnvironment = new Map<string, Set<string>>();
    for (const index of indexes) {
      for (const project of input.scopes[index]!.projects) {
        if (isWorktree(project)) continue;
        const folders = foldersByEnvironment.get(project.environmentId) ?? new Set<string>();
        folders.add(folderKey(project));
        foldersByEnvironment.set(project.environmentId, folders);
      }
    }
    const ambiguous = [...foldersByEnvironment.values()].some((folders) => folders.size > 1);
    if (ambiguous) {
      for (const index of indexes) {
        clusterOf.set(index, { order: index, bases: [input.scopes[index]!], attached: [] });
      }
      continue;
    }
    const cluster: Cluster = {
      order: indexes[0]!,
      bases: indexes.map((index) => input.scopes[index]!),
      attached: [],
    };
    clusterByName.set(name, cluster);
    for (const index of indexes) clusterOf.set(index, cluster);
  }

  // A worktree joins the project its thread names; else the project its managed path names. A
  // worktree whose project is unknown or ambiguous is not offered: GOAT 1 never lists worktrees.
  for (const index of worktreeOnly) {
    const scope = input.scopes[index]!;
    const sourceIndex = scope.projects
      .map((project) => worktreeSource.get(folderKey(project)))
      .map((ref) => (ref === undefined ? undefined : scopeIndexByRef.get(ref)))
      .find((source) => source !== undefined && source !== index);
    const pathSource = scope.projects
      .map((project) => managedWorktreeSourceFolder(project.workspaceRoot))
      .find((folder) => folder !== null);
    const cluster =
      (sourceIndex === undefined ? undefined : clusterOf.get(sourceIndex)) ??
      (pathSource == null ? undefined : clusterByName.get(pathSource.toLowerCase()));
    if (cluster) cluster.attached.push(scope);
  }

  const clusters = [...new Set(clusterOf.values())].sort((a, b) => a.order - b.order);
  return clusters.map((cluster) => {
    const first = cluster.bases[0]!;
    const checkouts = cluster.bases.flatMap((scope) =>
      scope.projects.filter((project) => !isWorktree(project)),
    );
    const projectRefs: ScopedProjectRef[] = [...cluster.bases, ...cluster.attached].flatMap(
      (scope) => scope.projectRefs,
    );
    const representative = isWorktree(first.representative) ? checkouts[0]! : first.representative;
    const scope: HomeProjectScope = {
      key: first.key,
      title: first.title,
      representative,
      projects: checkouts,
      projectRefs,
      pinned: cluster.bases.some((base) => base.pinned),
      archived: false,
    };
    const startEnvironment = input.startsOn?.(scope);
    const ordered = [
      ...checkouts.filter((project) => project.environmentId === startEnvironment),
      ...checkouts.filter((project) => project.environmentId !== startEnvironment),
    ];
    const machines = [
      ...new Set(
        ordered.flatMap((project) => {
          const label = input.environmentLabels.get(project.environmentId)?.trim();
          return label ? [label] : [];
        }),
      ),
    ];
    return {
      key: first.key,
      title: first.title,
      scope,
      machines,
      subtitle: pickerSubtitle(ordered, machines),
    };
  });
}

function pickerSubtitle(
  checkouts: ReadonlyArray<EnvironmentProject>,
  machines: ReadonlyArray<string>,
): string {
  const environments = new Set(checkouts.map((project) => project.environmentId));
  if (environments.size > 1) {
    const shown = machines.slice(0, 3);
    const more = environments.size - shown.length;
    return more > 0 ? shown.join(", ") + " +" + more : shown.join(", ");
  }
  const folders = [
    ...new Set(checkouts.map((project) => displayWorkspacePath(project.workspaceRoot))),
  ];
  const where = folders.length === 1 ? folders[0]! : folders.length + " folders";
  return machines[0] ? machines[0] + " · " + where : where;
}

/** Rows whose project name, folder or machine matches the search text. */
export function filterProjectPickerRows(
  rows: ReadonlyArray<ProjectPickerRow>,
  searchText: string,
): ReadonlyArray<ProjectPickerRow> {
  const query = searchText.trim().toLowerCase();
  if (!query) return rows;
  return rows.filter(
    (row) =>
      row.title.toLowerCase().includes(query) ||
      row.machines.some((machine) => machine.toLowerCase().includes(query)) ||
      row.scope.projects.some(
        (project) =>
          project.title.toLowerCase().includes(query) ||
          project.workspaceRoot.toLowerCase().includes(query) ||
          displayWorkspacePath(project.workspaceRoot).toLowerCase().includes(query),
      ),
  );
}
