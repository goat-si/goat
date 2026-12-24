import { ThreadDetailsLimits } from "./ThreadDetailsLimits";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import { isScratchProject } from "@goat2/client/project-paths";
import {
  useProject,
  useQuietThreadProjection,
  useQuietThreadShell,
  useServerConfig,
} from "../../state/entities";
import { ThreadDetailsThreadPrRows, threadShellHasPullRequest } from "./ThreadDetailsThreadPrRows";
import type {
  EditorId,
  EnvironmentId,
  ProjectId,
  ProjectScript,
  ResolvedKeybindingsConfig,
  ThreadId,
} from "@goat2/contracts";

import { deriveCloudTaskState } from "@goat2/client/runtime/state/cloudTask";
import { useAtomValue } from "@effect/atom-react";
import { type DraftId, useComposerDraftStore } from "../../composerDraftStore";
import { serverEnvironment } from "../../state/server";
import { type EnvMode, type EnvironmentOption } from "../BranchToolbar.logic";
import { BranchToolbar } from "../BranchToolbar";
import BaseGitActionsControl from "../GitActionsControl";
import ProjectScriptsControl, {
  type NewProjectScriptInput,
  type ProjectScriptActionResult,
} from "../ProjectScriptsControl";
import { memo, type ComponentProps } from "react";
import { ThreadDetailsCard } from "./ThreadDetailsCard";
import { ComputerUseHistorySection } from "./ComputerUseHistorySection";
import { OpenInPicker } from "./OpenInPicker";
import { ThreadDetailsSection } from "./ThreadDetailsSection";
import { deferredSurface } from "../../deferredSurface.ts";
import type { ThreadAutomationsPanelProps } from "./ThreadAutomationsPanel";
import { ThreadRelationshipsPanel } from "./ThreadRelationshipsControl";
import type { MachineWithoutProject } from "../../lib/runOnArrival";
import { useWebT } from "../../i18n/index.ts";

const DeferredThreadAutomationsPanel = deferredSurface<ThreadAutomationsPanelProps>(
  () => import("./ThreadAutomationsPanel").then((m) => m.ThreadAutomationsPanel),
  { failed: () => null },
);
const GitActionsControl = memo(BaseGitActionsControl);
const EMPTY_PROVIDER_STATUSES: readonly import("@goat2/contracts").ServerProvider[] = [];
const EMPTY_USAGE_SOURCES: import("@goat2/contracts").UsageLimitSourceSnapshots = [];

export interface ThreadDetailsPanelProps
  extends
    Pick<ComponentProps<typeof ThreadDetailsCard>, "anchor" | "handle" | "onPresentationChange">,
    Pick<
      ComponentProps<typeof BranchToolbar>,
      "sshDestination" | "sshOptions" | "sshDisabledReason" | "onSshDestinationChange"
    > {
  forceNewWorktree?: boolean;
  environmentId: EnvironmentId;
  threadId: ThreadId;
  projectId: ProjectId;
  worktreePath: string | null;
  isServerThread: boolean;
  draftId?: DraftId;
  activeProjectName: string | undefined;
  activeProjectScripts: ReadonlyArray<ProjectScript> | undefined;
  preferredScriptId: string | null;
  keybindings: ResolvedKeybindingsConfig;
  availableEditors: ReadonlyArray<EditorId>;
  showOpenInPicker: boolean;
  openInShortcutEnabled: boolean;
  gitCwd: string | null;
  workspaceMutationId?: string | null;
  isGitRepo: boolean;
  /** False when no worktree can come from this folder, so it offers no workspace modes. */
  offersWorkspaceModes: boolean;
  envLocked: boolean;
  availableEnvironments: readonly EnvironmentOption[];
  environmentsWithoutProject: readonly MachineWithoutProject[];
  autoEnvironmentLabel?: string | undefined;
  onAutoEnvironment?: (() => void) | undefined;
  onEnvironmentChange?: (environmentId: EnvironmentId) => void;
  onEnvModeChange: (mode: EnvMode) => void;
  envMode: EnvMode;
  activeThreadBranchOverride?: string | null;
  onActiveThreadBranchOverrideChange?: (branch: string | null) => void;
  startFromOrigin: boolean;
  onStartFromOriginChange: (startFromOrigin: boolean) => void;
  onCheckoutPullRequestRequest?: (reference: string) => void;
  onComposerFocusRequest: () => void;
  onOpenChanges?: () => void;
  onRunProjectScript: (script: ProjectScript) => void;
  onAddProjectScript: (input: NewProjectScriptInput) => Promise<ProjectScriptActionResult>;
  onUpdateProjectScript: (
    scriptId: string,
    input: NewProjectScriptInput,
  ) => Promise<ProjectScriptActionResult>;
  onDeleteProjectScript: (scriptId: string) => Promise<ProjectScriptActionResult>;
}

export function ThreadDetailsPanel(props: ThreadDetailsPanelProps) {
  const t = useWebT();
  const activeThreadRef = { environmentId: props.environmentId, threadId: props.threadId };
  const project = useProject(scopeProjectRef(props.environmentId, props.projectId));
  const config = useServerConfig(props.environmentId, { trackForgeLinking: false });
  // A No project thread's folder sits inside the shared scratch root, so it must never get git.
  // Until the config and project load, a No project thread looks like any other folder.
  const offersGit =
    props.gitCwd !== null &&
    config !== undefined &&
    project !== null &&
    !isScratchProject(project, config.scratchWorkspaceRoot);
  const quietThreadRef = props.draftId ? null : activeThreadRef;
  const thread = useQuietThreadShell(quietThreadRef);
  const hasPullRequest = threadShellHasPullRequest(thread);
  const projection = useQuietThreadProjection(quietThreadRef)?.projection;
  const selectedInstanceId = useComposerDraftStore(
    (store) =>
      store.getComposerDraft(props.draftId ?? activeThreadRef)?.activeProvider ??
      projection?.thread.providerInstanceId ??
      thread?.providerInstanceId,
  );
  const providers =
    useAtomValue(serverEnvironment.providersIgnoringCheckedAtAtom(props.environmentId)) ??
    EMPTY_PROVIDER_STATUSES;
  const selectedProvider = providers.find((provider) => provider.instanceId === selectedInstanceId);
  const draftModel = useComposerDraftStore((store) =>
    selectedInstanceId
      ? store.getComposerDraft(props.draftId ?? activeThreadRef)?.modelSelectionByProvider[
          selectedInstanceId
        ]?.model
      : undefined,
  );
  const threadModelSelection = projection?.thread.modelSelection ?? thread?.modelSelection;
  const selectedModel =
    draftModel ??
    (threadModelSelection !== undefined && threadModelSelection.instanceId === selectedInstanceId
      ? threadModelSelection.model
      : null);
  const { showLocalWorkspace } = deriveCloudTaskState(projection, selectedProvider);
  const branchToolbarProps = {
    showGitControls: props.isGitRepo,
    sshDestination: props.sshDestination,
    sshOptions: props.sshOptions,
    sshDisabledReason: props.sshDisabledReason,
    onSshDestinationChange: props.onSshDestinationChange,
    environmentId: props.environmentId,
    threadId: props.threadId,
    projectId: props.projectId,
    worktreePath: props.worktreePath,
    isServerThread: props.isServerThread,
    ...(props.draftId ? { draftId: props.draftId } : {}),
    onEnvModeChange: props.onEnvModeChange,
    startFromOrigin: props.startFromOrigin,
    onStartFromOriginChange: props.onStartFromOriginChange,
    envMode: props.envMode,
    ...(props.activeThreadBranchOverride !== undefined
      ? { activeThreadBranchOverride: props.activeThreadBranchOverride }
      : {}),
    ...(props.onActiveThreadBranchOverrideChange
      ? { onActiveThreadBranchOverrideChange: props.onActiveThreadBranchOverrideChange }
      : {}),
    envLocked: props.envLocked,
    forceNewWorktree: props.forceNewWorktree ?? false,
    onComposerFocusRequest: props.onComposerFocusRequest,
    ...(props.onCheckoutPullRequestRequest
      ? { onCheckoutPullRequestRequest: props.onCheckoutPullRequestRequest }
      : {}),
  };

  return (
    <ThreadDetailsCard
      threadRef={{ environmentId: props.environmentId, threadId: props.threadId }}
      anchor={props.anchor}
      handle={props.handle}
      onPresentationChange={props.onPresentationChange}
    >
      {(density) => (
        <>
          <ThreadDetailsSection
            headingId="thread-details-workspace-heading"
            title={t("details.workspace")}
            separated={false}
            showHeading={false}
          >
            <div className="flex flex-col">
              {density === "full" && showLocalWorkspace ? (
                <BranchToolbar
                  layout="panel"
                  panelSection="workspace"
                  availableEnvironments={props.availableEnvironments}
                  environmentsWithoutProject={props.environmentsWithoutProject}
                  {...(props.onEnvironmentChange
                    ? { onEnvironmentChange: props.onEnvironmentChange }
                    : {})}
                  autoEnvironmentLabel={props.autoEnvironmentLabel}
                  onAutoEnvironment={props.onAutoEnvironment}
                  {...branchToolbarProps}
                  // Workspace modes follow the composer's rule, not this folder's own status.
                  showGitControls={props.offersWorkspaceModes}
                />
              ) : null}

              {density !== "essential" && props.showOpenInPicker ? (
                <OpenInPicker
                  keybindings={props.keybindings}
                  environmentId={props.environmentId}
                  availableEditors={props.availableEditors}
                  openInCwd={props.gitCwd}
                  enableShortcut={props.openInShortcutEnabled}
                  displayMode="panel"
                />
              ) : null}

              {props.activeProjectScripts ? (
                <ProjectScriptsControl
                  environmentId={props.environmentId}
                  displayMode="panel"
                  scripts={props.activeProjectScripts}
                  preferredScriptId={props.preferredScriptId}
                  onRunScript={props.onRunProjectScript}
                  onAddScript={props.onAddProjectScript}
                  onUpdateScript={props.onUpdateProjectScript}
                  onDeleteScript={props.onDeleteProjectScript}
                />
              ) : null}
            </div>
          </ThreadDetailsSection>

          {showLocalWorkspace && (offersGit || hasPullRequest) ? (
            <ThreadDetailsSection
              headingId="thread-details-version-control-heading"
              title={t("details.versionControl")}
              showHeading={false}
              separated={density === "full"}
            >
              <div className="flex flex-col">
                {offersGit && props.isGitRepo ? (
                  <BranchToolbar layout="panel" panelSection="branch" {...branchToolbarProps} />
                ) : null}
                {/* Without a branch selector, linked pull requests still need somewhere to show. */}
                {!offersGit || !props.isGitRepo ? (
                  <ThreadDetailsThreadPrRows
                    threadRef={activeThreadRef}
                    project={project}
                    composerTarget={props.draftId ?? activeThreadRef}
                  />
                ) : null}
                {offersGit && props.gitCwd && props.activeProjectName ? (
                  <GitActionsControl
                    displayMode="panel"
                    compact={density !== "full"}
                    gitCwd={props.gitCwd}
                    workspaceMutationId={props.workspaceMutationId ?? null}
                    activeThreadRef={activeThreadRef}
                    {...(props.draftId ? { draftId: props.draftId } : {})}
                    {...(props.onOpenChanges ? { onOpenChanges: props.onOpenChanges } : {})}
                  />
                ) : null}
              </div>
            </ThreadDetailsSection>
          ) : null}

          {density !== "essential" && !props.draftId ? (
            <ThreadDetailsLimits
              providerInstanceId={selectedInstanceId ?? null}
              model={selectedModel}
              providers={providers}
              sources={config?.usageLimitSources ?? EMPTY_USAGE_SOURCES}
            />
          ) : null}

          {!props.draftId ? (
            <ComputerUseHistorySection
              environmentId={props.environmentId}
              threadId={props.threadId}
              hideWithoutPermission
            />
          ) : null}

          {density === "full" && !props.draftId ? (
            <DeferredThreadAutomationsPanel environmentId={props.environmentId} threadId={props.threadId} />
          ) : null}

          {density === "full" && !props.draftId ? (
            <ThreadRelationshipsPanel
              environmentId={props.environmentId}
              threadId={props.threadId}
            />
          ) : null}
        </>
      )}
    </ThreadDetailsCard>
  );
}
