// GOAT 2 seam (lane RP, owner P0 report 2026-12-07): the machine Add project works on.
// GOAT 1 lets a person pick the machine for a new project in the palette (CommandPalette.tsx:1045-1161 @ 916b5ccc1b2,
// action:add-project:<environmentId>:local/new/<source>). GOAT 2's New chat names that machine already in Run on, so
// every Add project entry point (the hero picker row and button, the sidebar, the palette command) works on the machine
// the New chat targets while New chat is showing. Before this, the palette listed other machines as offline, opened
// this machine's sources without saying so, and adding there switched the draft back to This machine.
import type { MachineRef } from "@goat2/contracts-rs";
import { webT } from "../../../../i18n/index.ts";
import { readNewThreadDraft } from "../newThreadDraft";
import { currentPalettePort } from "./palettePort";

/** The other machine the showing New chat runs on, or null (This machine, or New chat is not showing). */
export function addProjectTargetMachine(): MachineRef | null {
  if (currentPalettePort()?.isNewChatOpen?.() !== true) return null;
  return readNewThreadDraft().machine;
}

/** Why Add project cannot run on that machine from here, shown in place in the palette. */
export function remoteAddProjectRefusal(machine: MachineRef): string {
  return webT("newThread.addProject.remoteUnavailable", { name: machine.name.trim() || machine.nodeId });
}
