import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { repositoryGroupingKeyOf, type EnvironmentId } from "@goat2/contracts";

import type { NewTaskFleetMachine } from "./new-task-fleet-machines";
import type { NewTaskEnvironmentOption } from "./new-task-flow-types";
import { projectMatchTitle, workspaceFolderName } from "./new-task-project-selection";

/**
 * The machines New Thread's "on <machine>" picker offers. A draft without a project: all connected paired
 * machines and fleet machines. Otherwise the paired machines with a copy of the selected project's repository (every paired machine while a
 * fleet machine runs the draft, whose repository may be on none of them), then every machine of the paired hosts'
 * fleets, whatever projects it has (they load when it is picked).
 */
export function newTaskEnvironmentOptions(input: {
  readonly projects: ReadonlyArray<EnvironmentProject>;
  readonly selectedProject: EnvironmentProject | null;
  readonly savedConnectionsById: Readonly<
    Record<string, { readonly environmentLabel: string } | undefined>
  >;
  /** Non-null for a draft without a project. */
  readonly scratchEnvironments: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly environmentLabel: string;
  }> | null;
  readonly fleetMachines: ReadonlyArray<NewTaskFleetMachine>;
  readonly fleetTarget: NewTaskFleetMachine | null;
}): ReadonlyArray<NewTaskEnvironmentOption> {
  const { selectedProject, fleetTarget, fleetMachines } = input;
  if (input.scratchEnvironments !== null) {
    const paired = input.scratchEnvironments.map((environment) => ({
      environmentId: environment.environmentId,
      environmentLabel: environment.environmentLabel,
    }));
    const listed = fleetTarget && !fleetMachines.some((machine) => machine.environmentId === fleetTarget.environmentId) ? [...fleetMachines, fleetTarget] : fleetMachines;
    return [...paired, ...listed.map((machine) => ({ environmentId: machine.environmentId, environmentLabel: machine.label, fleet: machine }))];
  }
  const selectedRepositoryKey = selectedProject?.repositoryIdentity
    ? repositoryGroupingKeyOf(selectedProject.repositoryIdentity)
    : null;
  const selectedWorkspaceBasename = selectedProject
    ? workspaceFolderName(selectedProject.workspaceRoot)
    : null;
  const selectedProjectTitle = selectedProject ? projectMatchTitle(selectedProject) : null;
  const seen = new Set<EnvironmentId>();
  const result: Array<NewTaskEnvironmentOption> = [];
  const hostsSelectedRepository = (project: EnvironmentProject) => {
    if (
      fleetTarget !== null ||
      (selectedRepositoryKey === null && selectedWorkspaceBasename === null)
    ) {
      return true;
    }
    const projectKey = project.repositoryIdentity
      ? repositoryGroupingKeyOf(project.repositoryIdentity)
      : null;
    if (selectedRepositoryKey !== null && projectKey !== null) {
      return projectKey === selectedRepositoryKey;
    }
    return (
      (selectedWorkspaceBasename !== null &&
        workspaceFolderName(project.workspaceRoot) === selectedWorkspaceBasename) ||
      (selectedProjectTitle !== null && projectMatchTitle(project) === selectedProjectTitle)
    );
  };
  for (const project of input.projects) {
    if (!hostsSelectedRepository(project) || seen.has(project.environmentId)) continue;
    const environment = input.savedConnectionsById[project.environmentId];
    if (!environment) continue;
    seen.add(project.environmentId);
    result.push({
      environmentId: project.environmentId,
      environmentLabel: environment.environmentLabel,
    });
  }
  // The chosen fleet machine stays listed (never another one in its place) when it left the fleet.
  const listed =
    fleetTarget !== null &&
    !fleetMachines.some((machine) => machine.environmentId === fleetTarget.environmentId)
      ? [...fleetMachines, fleetTarget]
      : fleetMachines;
  for (const machine of listed) {
    result.push({ environmentId: machine.environmentId, environmentLabel: machine.label, fleet: machine });
  }
  return result;
}
