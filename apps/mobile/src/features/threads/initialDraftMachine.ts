import type { EnvironmentId } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { matchCarriedFleetProject } from "./new-task-project-selection";
import { noProjectStartLocation } from "./new-task-start-locations";
import type { NewTaskFlowContextValue } from "./new-task-flow-types";

export async function initialDraftMachine(
  id: EnvironmentId,
  suggested: EnvironmentProject | null,
  current: () => boolean,
  projects: readonly EnvironmentProject[],
  open: NewTaskFlowContextValue["openMachineProjects"],
  getSelectedProjectKey: () => string | null,
  setProject: NewTaskFlowContextValue["setProject"],
): Promise<boolean> {
  // Only a suggested project can move with the default. Never substitute a different checkout.
  const available =
    parseRemoteMachineKey(id) !== null
      ? await open(id, current)
      : projects.filter((project) => project.environmentId === id);
  if (!available || !current() || getSelectedProjectKey() !== null) return false;
  const match =
    suggested?.environmentId === id
      ? suggested
      : suggested && !suggested.isScratch
        ? matchCarriedFleetProject(available, suggested)
        : null;
  setProject(match ?? noProjectStartLocation(id));
  return true;
}
