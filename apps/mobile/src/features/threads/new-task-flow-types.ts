import type {
  ChatAttachment,
  EnvironmentId,
  ModelSelection,
  ProviderInteractionMode,
  ProviderOptionSelection,
  RuntimeMode,
  ServerConfig,
  ServerProvider,
  ThreadId,
} from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import type { VcsRef } from "@goat2/client-runtime/state/vcs";
import type { UploadedMobileAttachment } from "../../lib/attachmentUpload";
import type { TurnCommandMetadata } from "../../lib/commandMetadata";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import type { ModelOption, ProviderGroup } from "../../lib/modelOptions";
import type { buildProjectThreadStartTurnInput } from "../../lib/projectThreadStartTurn";
import type {
  ComposerDraft,
  ComposerDraftInsertion,
  ComposerDraftWorkspaceSelection,
} from "../../state/use-composer-drafts";
import type { QueuedThreadMessage } from "../../state/thread-outbox";
import type { HomeProjectScope } from "../home/homeThreadList";
import type { NewTaskFleetMachine } from "./new-task-fleet-machines";
import type { UnopenableRouteDraft } from "./use-new-task-route-flow";

export type WorkspaceMode = "local" | "worktree";

/** A machine New Thread can run on: a paired one, or (fleet) a machine of a paired host's fleet. */
export interface NewTaskEnvironmentOption {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly fleet?: NewTaskFleetMachine;
}

/** chooseProject: no single project there carries the draft's; the draft stays until one of its projects is picked. */
export type NewTaskFleetSwitchOutcome = "switched" | "chooseProject" | "failed";

/** A new thread on a fleet machine, started at once through the paired host that relays the machine. */
export interface NewTaskFleetThreadStart {
  readonly transportEnvironmentId: EnvironmentId;
  readonly machineLabel: string;
  readonly threadId: ThreadId;
  readonly input: ReturnType<typeof buildProjectThreadStartTurnInput>;
}

export type NewTaskFlowContextValue = {
  readonly activeNewTask: { readonly pendingKey: string | null } | null;
  readonly projectScopes: ReadonlyArray<HomeProjectScope>;
  readonly selectedEnvironmentId: EnvironmentId | null;
  /** True when a person picked the project or environment (or reopened a saved draft), not the fallback default. */
  readonly selectedEnvironmentChosen: boolean;
  readonly selectedProjectKey: string | null;
  readonly selectedModelKey: string | null;
  readonly workspaceMode: WorkspaceMode;
  readonly isGitRepo: boolean;
  readonly isGitRepoKnown: boolean;
  readonly canChooseWorkspace: boolean;
  /** Where the draft's agent will run: the selected worktree, else the project root. */
  readonly workspaceCwd: string | null;
  readonly resolveWorkspaceSelection: (
    selection: ComposerDraftWorkspaceSelection | undefined,
  ) => ComposerDraftWorkspaceSelection;
  readonly selectedBranchName: string | null;
  readonly selectedWorktreePath: string | null;
  readonly startFromOrigin: boolean;
  readonly pullRequestReference: string | undefined;
  readonly draftKey: string | null;
  readonly editingPendingTask: QueuedThreadMessage | null;
  readonly prompt: string;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly submitting: boolean;
  readonly branchesLoading: boolean;
  readonly availableBranches: ReadonlyArray<VcsRef>;
  readonly currentCheckoutBranchName: string | null;
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
  readonly planModeEnabled: boolean;
  readonly expandedProvider: string | null;
  readonly environments: ReadonlyArray<NewTaskEnvironmentOption>;
  readonly selectedProject: EnvironmentProject | null;
  readonly isScratchDraft: boolean;
  readonly modelOptions: ReadonlyArray<ModelOption>;
  readonly selectedModel: ModelSelection | null;
  readonly selectedModelOption: ModelOption | null;
  readonly selectedProviderStatus: ServerProvider | null;
  readonly providerGroups: ReadonlyArray<ProviderGroup>;
  readonly flowKey: string;
  readonly unopenableRouteDraft: UnopenableRouteDraft | null;
  readonly openMachineProjects: (
    id: EnvironmentId,
    current: () => boolean,
  ) => Promise<ReadonlyArray<EnvironmentProject> | null>;
  readonly initializeMachine: (
    id: EnvironmentId,
    suggested: EnvironmentProject | null,
    current: () => boolean,
  ) => Promise<boolean>;
  readonly setProject: (project: EnvironmentProject) => void;
  readonly getSelectedProjectKey: () => string | null;
  readonly selectEnvironment: (environmentId: EnvironmentId) => void;
  readonly switchEnvironment: (environmentId: EnvironmentId) => Promise<boolean>;
  readonly switchToFleetMachine: (environmentId: EnvironmentId) => Promise<NewTaskFleetSwitchOutcome>;
  /** The fleet machine the new thread runs on, or null on a paired machine. */
  readonly fleetTarget: NewTaskFleetMachine | null;
  /** The config the new thread's models come from (a fleet machine's providers on its relaying host's config). */
  readonly environmentServerConfig: ServerConfig | null;
  readonly buildFleetThreadStart: (
    metadata: TurnCommandMetadata,
    uploadedAttachments?: ReadonlyArray<UploadedMobileAttachment | ChatAttachment>,
    draftSnapshot?: ComposerDraft,
  ) => NewTaskFleetThreadStart | null;
  readonly switchingToEnvironmentId: EnvironmentId | null;
  readonly setSelectedModelKey: (
    key: string | null,
    options?: ReadonlyArray<ProviderOptionSelection>,
  ) => void;
  readonly setWorkspaceMode: (mode: WorkspaceMode) => void;
  readonly selectBranch: (branch: VcsRef) => void;
  readonly setStartFromOrigin: (value: boolean) => void;
  readonly beginEditingPendingTask: (messageId: string) => boolean;
  readonly finishEditingPendingTask: () => void;
  readonly cancelEditingPendingTask: () => void;
  readonly buildPendingTaskMessage: (
    metadata: TurnCommandMetadata,
    options?: {
      readonly currentCheckoutBranch?: string | null;
    },
  ) => QueuedThreadMessage | null;
  readonly setPrompt: (value: string) => void;
  readonly replaceAttachments: (attachments: ReadonlyArray<DraftComposerAttachment>) => void;
  /** Appends draft attachments; returns how many the live cap rejected. */
  readonly appendAttachments: (
    attachments: ReadonlyArray<DraftComposerAttachment>,
    insertion?: ComposerDraftInsertion,
  ) => number;
  readonly removeAttachment: (imageId: string) => void;
  readonly clearAttachments: () => void;
  readonly setSubmitting: (value: boolean) => void;
  readonly loadBranches: () => void;
  readonly setRuntimeMode: (value: RuntimeMode) => void;
  readonly setInteractionMode: (value: ProviderInteractionMode) => void;
  readonly setSelectedModelOptions: (
    value: ReadonlyArray<ProviderOptionSelection> | undefined,
  ) => void;
  readonly setExpandedProvider: (value: string | null) => void;
};
