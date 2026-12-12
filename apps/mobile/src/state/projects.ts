import type { EnvironmentId } from "@goat2/contracts";
import { createEnvironmentProjectAtoms } from "@goat2/client-runtime/state/projects";
import { createProjectEnvironmentAtoms } from "@goat2/client-runtime/state/projects";
import { Atom } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import { connectionAtomRuntime } from "../connection/runtime";
import { readMachineNewThreadOptionsCommand } from "./machine-new-thread-options";
import { environmentSnapshotAtom } from "./shell";
import { serverEnvironment } from "./server";
import { GOAT2_NO_PROJECT_ROOT } from "@goat2/client";

// GOAT 2 (goat2_worktree_projects): a host's threads outside every repository sit in the folder project "No project"
// (root "~", folderPlacement.ts). The project list reads it as GOAT 1's Scratch project (isScratch,
// projectEntities.ts), so GOAT 1's grouping shows one "No project" group and the new-task picker leaves it out. Only
// the project list sees this root: the server config itself keeps saying the host offers no Scratch start.
const projectScratchConfigAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => {
    const config = get(serverEnvironment.configValueAtom(environmentId));
    return config === null
      ? null
      : { scratchWorkspaceRoot: config.scratchWorkspaceRoot ?? GOAT2_NO_PROJECT_ROOT };
  }).pipe(Atom.withLabel(`mobile-project-scratch-config:${environmentId}`)),
);

export const environmentProjects = createEnvironmentProjectAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: environmentSnapshotAtom,
  serverConfigValueAtom: projectScratchConfigAtom,
});
export const projectEnvironment = Object.assign(
  createProjectEnvironmentAtoms(connectionAtomRuntime, {
    projectAtom: environmentProjects.projectAtom,
  }),
  {
    /** A machine of the environment's fleet: its projects and models for a new thread there. */
    readMachineNewThreadOptions: readMachineNewThreadOptionsCommand,
  },
);
