// New Thread on a machine of a paired host's Pen 2 fleet (owner P0 2026-12-12). The provider keeps its draft and
// project rules; this hook holds what is the fleet's: the machines New Thread lists, the one it targets, that machine's
// projects and models, the relaying host's link to it while New Thread shows it, and its thread start.
import {
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  subscribeMobileFleetSnapshots,
  type MobileFleetSnapshot,
} from "@goat2/client/fleet-interest";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import {
  ThreadId,
  type EnvironmentId,
  type ModelSelection,
  type RuntimeMode,
  type ServerConfig,
  type VcsListRefsResult,
} from "@goat2/contracts";
import { useEffect, useSyncExternalStore } from "react";

import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { machineTransportId } from "../../lib/fleetMachineKey";
import type { TurnCommandMetadata } from "../../lib/commandMetadata";
import { resolveSelectableModelSelection } from "../../lib/modelOptions";
import { buildProjectThreadStartTurnInput } from "../../lib/projectThreadStartTurn";
import { queuedWorktreeBranchName } from "../../lib/queuedWorktreeBranch";
import { useProjects } from "../../state/entities";
import { resolveProviderInteractionMode } from "../../state/legacy-plan-mode";
import { projectEnvironment } from "../../state/projects";
import { useAtomCommand } from "../../state/use-atom-command";
import type { ComposerDraft, ComposerDraftWorkspaceSelection } from "../../state/use-composer-drafts";
import {
  clearNewTaskFleetMachineOptions,
  listNewTaskFleetMachines,
  newTaskFleetMachineProjects,
  newTaskFleetMachineProjectsFrom,
  newTaskFleetMachineSelectable,
  newTaskFleetMachineServerConfig,
  newTaskFleetTarget,
  setNewTaskFleetMachineOptions,
  useNewTaskFleetMachineOptions,
} from "./new-task-fleet-machines";
import type { NewTaskFleetThreadStart } from "./new-task-flow-types";

const NO_FLEET_SNAPSHOTS: ReadonlyArray<MobileFleetSnapshot> = [];
const subscribeNothing = () => () => {};
const readNoFleetSnapshots = () => NO_FLEET_SNAPSHOTS;

/**
 * The paired machines' projects, then those of the fleet machine New Thread last opened (one at a time), so its
 * projects are selected, stamped on drafts and listed like a paired machine's.
 */
export function useNewTaskProjects(): ReadonlyArray<EnvironmentProject> {
  const shellProjects = useProjects();
  const fleetProjects = newTaskFleetMachineProjects(useNewTaskFleetMachineOptions());
  return fleetProjects.length === 0 ? shellProjects : [...shellProjects, ...fleetProjects];
}

/** A fleet machine's checkout, from its refs (no git_status of another machine without a thread there). */
export function fleetCheckoutBranch(refs: VcsListRefsResult | null | undefined): string | null {
  return refs?.refs.find((ref) => ref.current && ref.isRemote !== true)?.name ?? null;
}

export function useNewTaskFleet(input: {
  readonly isActive: boolean;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly connectedEnvironments: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly connectionState: string;
  }>;
  readonly pairedEnvironmentIds: ReadonlyArray<string>;
  readonly serverConfigs: { get(environmentId: EnvironmentId): ServerConfig | undefined };
}) {
  const gt = useSafeGT();
  const { isActive, selectedEnvironmentId } = input;
  // The fleet the phone already follows (no frame of its own); read only while this New Thread is the active one.
  const snapshots = useSyncExternalStore(
    isActive ? subscribeMobileFleetSnapshots : subscribeNothing,
    isActive ? getMobileFleetSnapshots : readNoFleetSnapshots,
    isActive ? getMobileFleetSnapshots : readNoFleetSnapshots,
  );
  const options = useNewTaskFleetMachineOptions();
  const machines = listNewTaskFleetMachines({
    snapshots,
    connectedTransportIds: new Set(
      input.connectedEnvironments
        .filter((environment) => environment.connectionState === "connected")
        .map((environment) => String(environment.environmentId)),
    ),
    pairedEnvironmentIds: new Set(input.pairedEnvironmentIds),
    preferredTransportId:
      selectedEnvironmentId === null ? null : machineTransportId(selectedEnvironmentId),
  });
  // A fleet machine runs the new thread: its projects, models and branches come through the paired host that relays it.
  const target = newTaskFleetTarget(selectedEnvironmentId, machines);
  const serverConfig =
    target === null
      ? null
      : newTaskFleetMachineServerConfig(
          input.serverConfigs.get(target.transportEnvironmentId) ?? null,
          options.get(String(target.environmentId))?.providers ?? [],
        );
  const heldTransport = isActive && target !== null ? String(target.transportEnvironmentId) : null;
  const heldNodeId = target?.machine.nodeId ?? null;
  const heldName = target?.machine.name ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the relaying host's link to New Thread's fleet machine (focus, opened once, which wakes an idle link) while this New Thread shows it, so the thread started there arrives at once; released when New Thread closes or another machine is chosen.
  useEffect(() => {
    if (heldTransport === null || heldNodeId === null || heldName === null) return;
    return holdMobileMachineInterest(heldTransport, { nodeId: heldNodeId, name: heldName }, "focus", {
      open: true,
    });
  }, [heldTransport, heldNodeId, heldName]);
  const readOptions = useAtomCommand(projectEnvironment.readMachineNewThreadOptions, {
    reportFailure: false,
  });
  /**
   * Opens a listed fleet machine that can take a thread: loads its projects (under its key) and models through the
   * paired host that relays it, and keeps them while the pick is current. Null when it cannot open there; while the
   * pick is current the person is told why (the host's own words when it refused).
   */
  const open = async (
    environmentId: EnvironmentId,
    isCurrent: () => boolean,
  ): Promise<ReadonlyArray<EnvironmentProject> | null> => {
    const machine = machines.find((candidate) => candidate.environmentId === environmentId);
    if (machine === undefined || !newTaskFleetMachineSelectable(machine.status)) return null;
    const result = await readOptions({
      environmentId: machine.transportEnvironmentId,
      input: { machine: machine.machine },
    });
    if (!isCurrent()) return null;
    if (result._tag !== "Success") {
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        Dialog.alert(
          gt("Could not open {machine}", { machine: machine.label }),
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : gt("{machine} did not answer. Try again.", { machine: machine.label }),
        );
      }
      return null;
    }
    const projects = newTaskFleetMachineProjectsFrom(machine.environmentId, result.value.projects);
    if (projects.length === 0) {
      Dialog.alert(
        gt("{machine} has no projects yet", { machine: machine.label }),
        gt(
          "Add a project on {machine} from GOAT on a computer, or pair this phone with {machine}, then start the thread here.",
          { machine: machine.label },
        ),
      );
      return null;
    }
    setNewTaskFleetMachineOptions(machine.environmentId, {
      projects,
      providers: result.value.providers,
      addProject: result.value.addProject,
    });
    return projects;
  };
  return {
    machines,
    target,
    serverConfig,
    open,
    isListed: (environmentId: EnvironmentId) =>
      machines.some((candidate) => candidate.environmentId === environmentId),
    /** Leaving the fleet machine for a paired one drops its projects. */
    forget: clearNewTaskFleetMachineOptions,
  };
}

/**
 * The start of a new thread on the fleet machine New Thread targets, sent through the paired host that relays it.
 * Its thread id names that machine ('goat2-remote:<node>:<id>'), which makes the session send start_thread with it.
 * The machine keeps its own checkout: Local runs there as it is (no checkout without a thread there, as the desktop's
 * Run on), an existing worktree runs in that worktree, and a new worktree starts from the chosen base.
 */
export function buildNewTaskFleetThreadStart(input: {
  readonly target: ReturnType<typeof newTaskFleetTarget>;
  readonly project: EnvironmentProject | null;
  readonly draft: ComposerDraft | null;
  readonly resolveWorkspace: (
    selection: ComposerDraftWorkspaceSelection | undefined,
  ) => ComposerDraftWorkspaceSelection;
  readonly metadata: TurnCommandMetadata;
  /** The fleet machine's models (newTaskFleetMachineServerConfig). */
  readonly serverConfig: ServerConfig | null;
  readonly fallbackModel: ModelSelection | null;
  readonly defaultRuntimeMode: RuntimeMode;
  readonly startFromOrigin: boolean;
}): NewTaskFleetThreadStart | null {
  const { target, project, draft, metadata, serverConfig } = input;
  if (target === null || project === null || draft === null) return null;
  // The relayed start carries no attachments (execute_remote_start refuses them): never build one that would drop them.
  if (draft.attachments.length > 0) return null;
  const text = draft.text.trim();
  const modelSelection =
    resolveSelectableModelSelection(serverConfig, draft.modelSelection ?? null, project.id) ??
    input.fallbackModel;
  if (text.length === 0 || modelSelection === null) return null;
  const workspace = input.resolveWorkspace(draft.workspaceSelection);
  const mode = workspace.mode;
  const worktreePath = mode === "worktree" ? null : (workspace.worktreePath ?? null);
  const threadId = ThreadId.make(encodeRemoteMachineThreadId(target.machine.nodeId, metadata.threadId));
  return {
    transportEnvironmentId: target.transportEnvironmentId,
    machineLabel: target.label,
    threadId,
    input: buildProjectThreadStartTurnInput({
      projectId: project.id,
      projectCwd: project.workspaceRoot,
      threadId,
      commandId: metadata.commandId,
      messageId: metadata.messageId,
      createdAt: metadata.createdAt,
      text,
      ...(draft.context ? { context: draft.context } : {}),
      uploadedAttachments: [],
      modelSelection,
      runtimeMode: draft.runtimeMode ?? input.defaultRuntimeMode,
      interactionMode: resolveProviderInteractionMode(
        serverConfig?.providers.find((candidate) => candidate.instanceId === modelSelection.instanceId),
        draft.interactionMode,
      ),
      workspaceMode: mode,
      branch: mode === "worktree" || worktreePath !== null ? (workspace.branch ?? null) : null,
      worktreePath,
      startFromOrigin: (workspace.startFromOrigin ?? input.startFromOrigin) === true,
      worktreeBranchName: queuedWorktreeBranchName(metadata.commandId),
    }),
  };
}
