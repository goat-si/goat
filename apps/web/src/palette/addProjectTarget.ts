// GOAT 2 seam (lane RP + Track 2 multi-machine Add Project parity): the machine Add project works on.
// Supports both (1) New chat's Run on machine fast path and (2) picking ANY online fleet machine from
// Sidebar +, Command Palette, Empty state, or NewThreadMachinePicker, browsing/creating folders on that
// machine, and landing directly in New Chat targeted to that machine + project.
import { EnvironmentId } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { readLatestFleetFeed } from "../fleet/fleetFeedStore.ts";
import { webT } from "../i18n/index.ts";
import { readNewThreadDraft } from "../newThreadDraft";
import { newThreadMachineRows, readMachineProjects, setMachineProjects, projectTitles } from "../newThreadMachines";
import type { HostClient } from "../host/client.ts";
import { currentPalettePort } from "./palettePort";

/** Explicit machine requested via openCommandPalette({ open: "add-project", machine }). */
let pendingAddProjectMachine: MachineRef | null = null;
let remoteResolveGen = 0;
let remoteResolvePendingNodeId: string | null = null;

export function setPendingAddProjectMachine(machine: MachineRef | null): void {
  pendingAddProjectMachine = machine;
}

export function consumePendingAddProjectMachine(): MachineRef | null {
  const next = pendingAddProjectMachine;
  pendingAddProjectMachine = null;
  return next;
}

/** Starts a remote Add Project lookup; returns null if the same machine is already resolving. */
export function beginRemoteAddProjectResolve(nodeId: string, markPending: boolean): number | null {
  if (remoteResolvePendingNodeId === nodeId) return null;
  remoteResolveGen += 1;
  if (markPending) remoteResolvePendingNodeId = nodeId;
  return remoteResolveGen;
}

/** Completes a remote Add Project lookup; returns true only if still the active generation. */
export function finishRemoteAddProjectResolve(nodeId: string, gen: number): boolean {
  if (remoteResolvePendingNodeId === nodeId) remoteResolvePendingNodeId = null;
  return remoteResolveGen === gen;
}

/** Invalidates any in-flight remote Add Project lookup (on view pop or cancel). */
export function cancelRemoteAddProjectResolve(): void {
  remoteResolveGen += 1;
  remoteResolvePendingNodeId = null;
}

/** The other machine the showing New chat runs on, or null (This machine, or New chat is not showing). */
export function addProjectTargetMachine(): MachineRef | null {
  if (currentPalettePort()?.isNewChatOpen?.() !== true) return null;
  return readNewThreadDraft().machine;
}

export const machineLabel = (machine: MachineRef): string => machine.name.trim() || machine.nodeId;

/** Returns the cached `addProject` capability for a remote machine, or null if not yet queried. */
export function cachedRemoteAddProjectCapability(nodeId: string): boolean | null {
  const draft = readNewThreadDraft();
  if (draft.machine?.nodeId === nodeId && draft.remoteAddProject !== null) {
    return draft.remoteAddProject;
  }
  const entry = readMachineProjects().get(nodeId);
  if (entry?.status === "ready" && typeof entry.addProject === "boolean") {
    return entry.addProject;
  }
  return null;
}

/** Whether Add project can run on that machine from here: its environment, or what to say in place. */
export function remoteAddProjectTarget(
  machine: MachineRef,
): { readonly ok: true; readonly environmentId: EnvironmentId } | { readonly ok: false; readonly notice: string } {
  const name = machineLabel(machine);
  const capability = cachedRemoteAddProjectCapability(machine.nodeId);
  if (capability === null) {
    return { ok: false, notice: webT("newThread.addProject.remoteUnknown", { name }) };
  }
  if (!capability) {
    return { ok: false, notice: webT("newThread.addProject.remoteOutdated", { name }) };
  }
  return { ok: true, environmentId: EnvironmentId.make(machine.nodeId) };
}

/** Queries `get_machine_new_thread_options` on demand when a user picks a remote machine in Add Project
 * whose capability has not been cached yet (and dials an idle peer first for #5517 Bug 3). */
export async function resolveRemoteAddProjectTarget(
  client: Pick<HostClient, "command" | "openMachine"> | null,
  machine: MachineRef,
): Promise<{ readonly ok: true; readonly environmentId: EnvironmentId } | { readonly ok: false; readonly notice: string }> {
  const cached = cachedRemoteAddProjectCapability(machine.nodeId);
  if (cached !== null) return remoteAddProjectTarget(machine);
  if (!client) return remoteAddProjectTarget(machine);
  void client.openMachine?.(machine);
  try {
    const result = await client.command({ type: "get_machine_new_thread_options", machine });
    const options = result.ok ? result.value?.machineNewThreadOptions : undefined;
    if (!options) {
      return { ok: false, notice: webT("newThread.addProject.remoteUnknown", { name: machineLabel(machine) }) };
    }
    const addProject = options.addProject === true;
    setMachineProjects(machine.nodeId, {
      status: "ready",
      at: Date.now(),
      titles: projectTitles(options.projects),
      projects: options.projects.filter((p) => !p.archivedAt && !p.deletedAt),
      addProject,
    });
    if (!addProject) {
      return { ok: false, notice: webT("newThread.addProject.remoteOutdated", { name: machineLabel(machine) }) };
    }
    return { ok: true, environmentId: EnvironmentId.make(machine.nodeId) };
  } catch {
    return { ok: false, notice: webT("newThread.addProject.remoteUnknown", { name: machineLabel(machine) }) };
  }
}

/** All online fleet remote machines that can be offered in the palette's Add Project machine picker. */
export function onlineFleetRemoteMachines(): ReadonlyArray<MachineRef> {
  const { snapshot, live } = readLatestFleetFeed();
  if (!snapshot || !live) return [];
  const localNodeId = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const rows = newThreadMachineRows(snapshot, live, localNodeId, "");
  return rows.flatMap((row) => (row.available && row.machine ? [row.machine] : []));
}

/**
 * Resolves a newly joined/approved remote machine strictly by exact `nodeId`, or by a 1:1 unique
 * case-insensitive display `name` match. Returns `null` on ambiguity so 1-click dispatch never targets
 * a different machine.
 */
export function matchUniqueRemoteMachine(
  remotes: ReadonlyArray<MachineRef>,
  target: { readonly nodeId?: string | null; readonly name?: string | null },
): MachineRef | null {
  const nodeId = target.nodeId?.trim();
  if (nodeId) {
    return remotes.find((m) => m.nodeId === nodeId) ?? null;
  }
  const name = target.name?.trim().toLowerCase();
  if (!name) return null;
  const matches = remotes.filter((m) => m.name.trim().toLowerCase() === name);
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

/** The machine an environment of the palette's Add project stands for: either the New chat's remote machine
 * (when it accepts Add project) or any online fleet remote machine that accepts Add project (not known-outdated). */
export function addProjectMachineFor(environmentId: EnvironmentId | string | null): MachineRef | null {
  if (environmentId === null) return null;
  const draftMachine = addProjectTargetMachine();
  if (draftMachine !== null && draftMachine.nodeId === environmentId) {
    return readNewThreadDraft().remoteAddProject === true ? draftMachine : null;
  }
  const fleetMatch = onlineFleetRemoteMachines().find((m) => m.nodeId === environmentId) ?? null;
  if (fleetMatch === null) return null;
  const cap = cachedRemoteAddProjectCapability(fleetMatch.nodeId);
  return cap === false ? null : fleetMatch;
}

/** The palette's Sources heading for another machine ("Add project on cc-07"); null on this machine. */
export function addProjectSourcesLabel(environmentId: EnvironmentId | string): string | null {
  const machine = addProjectMachineFor(environmentId);
  return machine === null ? null : webT("newThread.addProject.sourcesOn", { name: machineLabel(machine) });
}

/** Human status line matching NewThreadMachinePicker so "Choose a machine" and "Run on" never disagree. */
export function fleetMachineStatusSummary(environmentId: string, isPrimary: boolean): string | null {
  const { snapshot, live } = readLatestFleetFeed();
  if (!snapshot) return null;
  const localNodeId = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const rows = newThreadMachineRows(snapshot, live, localNodeId, webT("newThread.thisMachine"));
  const row = isPrimary ? rows[0] : rows.find((candidate) => candidate.machine?.nodeId === environmentId);
  if (!row) return null;
  if (row.reconnecting) return webT("fleet.status.reconnecting");
  if (row.linkConnecting) return webT("fleet.add.connectingShort");
  if (row.lastKnown && row.state === "online") return webT("fleet.status.lastKnown");
  switch (row.state) {
    case "online": {
      const parts = [
        row.health === "critical"
          ? webT("newThread.machine.overloaded")
          : row.health === "elevated"
            ? webT("newThread.machine.underLoad")
            : webT("settings.machines.status.online"),
      ];
      if (row.attention > 0) parts.push(webT("newThread.machine.needsYouCount", { count: row.attention }));
      if (row.running > 0) parts.push(webT("fleet.status.runningCount", { count: row.running }));
      if (row.held > 0) parts.push(webT("newThread.machine.heldCount", { count: row.held }));
      return parts.join(" · ");
    }
    case "offline":
      return webT("fleet.status.offline");
    case "goat_off":
    case "switched_off":
      return webT("fleet.status.switchedOff");
    case "update_needed":
      return webT("fleet.status.updateAvailable");
    case "blocked":
      return webT("fleet.status.needsAttention");
    default:
      return webT("fleet.status.unknown");
  }
}
