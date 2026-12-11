// GOAT 2 seam (lane RP, owner P0 2026-12-07): the machine Add project works on.
// GOAT 1 lets a person pick the machine for a new project in the palette (CommandPalette.tsx:1045-1161 @ 916b5ccc1b2,
// action:add-project:<environmentId>:local/new/<source>). GOAT 2's New chat names that machine already in Run on, so
// every Add project entry point (the hero picker row and button, the sidebar, the palette command) works on the machine
// the New chat targets while New chat is showing: the palette opens that machine's sources, and browsing, opening and
// creating a folder go to it (`machine` on browse_directory / open_project_folder / create_project, host capability
// ui_remote_panels.add_project/1). A machine that cannot take it says so in place.
import { EnvironmentId } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { webT } from "../../../../i18n/index.ts";
import { readNewThreadDraft } from "../newThreadDraft";
import { currentPalettePort } from "./palettePort";

/** The other machine the showing New chat runs on, or null (This machine, or New chat is not showing). */
export function addProjectTargetMachine(): MachineRef | null {
  if (currentPalettePort()?.isNewChatOpen?.() !== true) return null;
  return readNewThreadDraft().machine;
}

export const machineLabel = (machine: MachineRef): string => machine.name.trim() || machine.nodeId;

/** Whether Add project can run on that machine from here: its environment, or what to say in place. */
export function remoteAddProjectTarget(
  machine: MachineRef,
): { readonly ok: true; readonly environmentId: EnvironmentId } | { readonly ok: false; readonly notice: string } {
  const draft = readNewThreadDraft();
  const name = machineLabel(machine);
  if (draft.machine?.nodeId !== machine.nodeId || draft.remoteAddProject === null) {
    return { ok: false, notice: webT("newThread.addProject.remoteUnknown", { name }) };
  }
  if (!draft.remoteAddProject) return { ok: false, notice: webT("newThread.addProject.remoteOutdated", { name }) };
  return { ok: true, environmentId: EnvironmentId.make(machine.nodeId) };
}

/** The machine an environment of the palette's Add project stands for: the New chat's other machine when it takes Add
 * project from here, else null (this machine, or any other environment). */
export function addProjectMachineFor(environmentId: EnvironmentId | string | null): MachineRef | null {
  if (environmentId === null) return null;
  const machine = addProjectTargetMachine();
  if (machine === null || machine.nodeId !== environmentId) return null;
  return readNewThreadDraft().remoteAddProject === true ? machine : null;
}

/** The palette's Sources heading for another machine ("Add project on cc-07"); null on this machine. */
export function addProjectSourcesLabel(environmentId: EnvironmentId | string): string | null {
  const machine = addProjectMachineFor(environmentId);
  return machine === null ? null : webT("newThread.addProject.sourcesOn", { name: machineLabel(machine) });
}
