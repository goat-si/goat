// GOAT 2 seam (lane F, owner new-thread brief part 1 slice 2): the new thread's v1 BranchToolbar (components/BranchToolbar.tsx,
// lifted verbatim), with the props v1 ChatView gives a draft (ChatView.tsx:3929-3972 @916b5ccc1b2). GOAT 2 has one machine
// (the primary environment, so v1 shows no machine picker), no SSH destinations and no clones. The draft's workspace
// (local / new worktree, ref, start from origin) lives in the new-thread draft (newThreadDraft.ts) and goes out as
// start_thread's workspaceStrategy. GOAT 2 difference: v1 offers workspace modes only for a git project
// (offersWorkspaceModes, BranchToolbar.logic.ts:77); GOAT 2 cannot tell a git folder until the host lists refs
// (lane C list_refs), so every chosen project offers them and the host's answer says when it cannot.
import { useLayoutEffect, type ReactNode } from "react";
import { EnvironmentId, ProjectId } from "@goat2/contracts";
import { BranchToolbar } from "./components/BranchToolbar";
import { BranchToolbarBranchSelector } from "./components/BranchToolbarBranchSelector";
import { BranchToolbarEnvModeSelector } from "./components/BranchToolbarEnvModeSelector";
import { ComposerSurface } from "./components/chat/ComposerSurface";
import type { EnvironmentOption } from "./components/BranchToolbar.logic";
import type { DraftId } from "./composerDraftStore";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "./environment";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, additionalNewThreadRoots, applyNewThreadDefault, chooseNewThreadEnvMode, listedProjects, newThreadProject, setNewThreadWorkspace, useNewThreadDraft } from "./newThreadDraft";
import type { ThreadId } from "@goat2/contracts";
import { NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { isHostedWeb } from "./hosted/hostedHttp";
import { FolderWorkspacePicker } from "./FolderWorkspacePicker";
import { NewThreadFolderPicker } from "./NewThreadFolderPicker";
import { useExecutionMachine } from "./executionMachine.tsx";
import { useOptionalHostClient } from "./host/HostProvider.tsx";
import { setGoat2RefsClient } from "./state/vcs";
import { useWebLocale, useWebT } from "./i18n/index.ts";
import { CloudControlSlot } from "./cloud-agents/CloudSlots.tsx";
import { useCloudAgentsFlag } from "./cloud-agents/cloudAgentsFlag.ts";
import { useCloudDraft } from "./cloud-agents/cloudDraftStore.ts";

function NewThreadToolbarContent({ hasHostClient, hasMachinePicker, trailing, supportsAdditionalFolders }: { readonly hasHostClient: boolean; readonly hasMachinePicker: boolean; readonly trailing?: ReactNode; readonly supportsAdditionalFolders: boolean }) {
  const draft = useNewThreadDraft();
  const t = useWebT();
  const locale = useWebLocale();
  const offersCloud = useCloudAgentsFlag(useOptionalHostClient());
  const inCloud = useCloudDraft().target !== null;
  const project = newThreadProject(draft);
  const missingProject = !draft.namedWorkspace && draft.projectId !== GOAT2_SCRATCH_PROJECT_ID && draft.hostProjects.some((p) =>
    !p.archivedAt && !p.deletedAt && (draft.projectId === p.id || (draft.projectId === null && project.id === GOAT2_SCRATCH_PROJECT_ID)),
  ) && (draft.projectId === null || !listedProjects().some((p) => p.id === draft.projectId));
  const environments: ReadonlyArray<EnvironmentOption> = [
    { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(project.id), label: localMachineLabel(undefined, locale), isPrimary: true, machine: "laptop" },
  ];
  const remoteOffersWorktree = draft.machine !== null && project.id !== GOAT2_SCRATCH_PROJECT_ID && draft.worktreeProjectIds.includes(project.id);
  const showGitControls = !draft.machine && !draft.namedWorkspace && project.id !== GOAT2_SCRATCH_PROJECT_ID;

  const branch = (machine: string | null) => <BranchToolbarBranchSelector
    environmentId={machine === null ? GOAT2_ENVIRONMENT_ID : EnvironmentId.make(machine)}
    threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
    draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
    envLocked={false}
    effectiveEnvModeOverride={machine === null ? draft.workspace.envMode : "worktree"}
    startFromOrigin={draft.workspace.startFromOrigin}
    onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
    className="min-w-0 flex-initial"
  />;

  // A cloud agent works on the provider's machine: of this row, a start reads only the branch it begins from (draftCheckout.ts).
  if (inCloud) {
    return (
      <div data-new-thread-toolbar="cloud" className="pointer-events-auto">
        <ComposerSurface.ContextStrip className="items-center gap-1 text-xs font-normal text-foreground/75 dark:text-muted-foreground">
          {showGitControls ? branch(null) : draft.machine && remoteOffersWorktree && draft.workspace.envMode === "worktree" ? branch(draft.machine.nodeId) : null}
          <CloudControlSlot />
        </ComposerSurface.ContextStrip>
      </div>
    );
  }

  // Omit the sub-tray completely when there are no visible controls (e.g. No project on a single-machine host).
  const showWorkspaces = hasHostClient && !draft.machine && !isHostedWeb();
  const showFolders = !draft.namedWorkspace && !draft.machine && (supportsAdditionalFolders || additionalNewThreadRoots(draft).length > 0);
  if (!showWorkspaces && !showFolders && !hasMachinePicker && !remoteOffersWorktree && !missingProject && !showGitControls) {
    return trailing || offersCloud ? (
      <div data-new-thread-toolbar="" className="pointer-events-auto">
        <ComposerSurface.ContextStrip className="items-center gap-1 text-xs font-normal text-foreground/75 dark:text-muted-foreground"><CloudControlSlot />{trailing}</ComposerSurface.ContextStrip>
      </div>
    ) : null;
  }

  return (
    <div data-new-thread-toolbar="" className="pointer-events-auto">
      {/* One row from 36rem on: the controls share the width, cut their labels and name themselves on hover. */}
      <ComposerSurface.ContextStrip className="flex-wrap items-center gap-0.75 @min-[36rem]/composer-surface:flex-nowrap @min-[36rem]/composer-surface:[&_button[data-composer-context-control]]:min-w-0 @min-[36rem]/composer-surface:[&_button[data-composer-context-control]]:shrink @min-[50rem]/composer-surface:gap-1 text-xs font-normal text-foreground/75 dark:text-muted-foreground">
      {hasHostClient ? <NewThreadMachinePicker /> : null}
      {draft.machine ? remoteOffersWorktree ? <>
        <BranchToolbarEnvModeSelector
          envLocked={false}
          effectiveEnvMode={draft.workspace.envMode}
          activeWorktreePath={null}
          onEnvModeChange={chooseNewThreadEnvMode}
        />
        {draft.workspace.envMode === "worktree" ? branch(draft.machine.nodeId) : null}
      </> : null : missingProject ? (
        <span role="status" className="text-sm text-muted-foreground">{t("newThread.projectDetailsUnavailable")}</span>
      ) : showGitControls ? <div className="contents [&>[data-slot=composer-context-strip]]:contents [&>[data-slot=composer-context-strip]]:before:hidden"><BranchToolbar
        environmentId={GOAT2_ENVIRONMENT_ID}
        threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
        projectId={project.id}
        worktreePath={null}
        isServerThread={false}
        showGitControls={showGitControls}
        draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
        envMode={draft.workspace.envMode}
        onEnvModeChange={chooseNewThreadEnvMode}
        startFromOrigin={draft.workspace.startFromOrigin}
        onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
        envLocked={false}
        availableEnvironments={environments}
        packStart
      /></div> : null}
      {showWorkspaces && <FolderWorkspacePicker key={`saved:${draft.machineRevision}`} supported={supportsAdditionalFolders} />}
      {showFolders && <NewThreadFolderPicker key={draft.machineRevision} supported={supportsAdditionalFolders} />}
      <CloudControlSlot />
      {trailing}
      </ComposerSurface.ContextStrip>
    </div>
  );
}

function NewThreadToolbarWithHost({ trailing, supportsAdditionalFolders }: { readonly trailing?: ReactNode; readonly supportsAdditionalFolders: boolean }) {
  const draft = useNewThreadDraft();
  const { rows, resolved } = useExecutionMachine();
  // ratchet-allow react-effect-hooks -- synchronize the shared composer draft before paint, including Cmd+J.
  useLayoutEffect(() => {
    applyNewThreadDefault(draft.generation, resolved);
  }, [draft.generation, resolved]);
  const hasMachinePicker = draft.blocked !== null || draft.machine !== null || rows.length > 1;
  return <NewThreadToolbarContent hasHostClient hasMachinePicker={hasMachinePicker} trailing={trailing} supportsAdditionalFolders={supportsAdditionalFolders} />;
}

/** trailing: the composer footer's right end (MUX-2: the quiet "Open terminal (⌘J)" ghost, ml-auto). */
export function NewThreadToolbar({ trailing, supportsAdditionalFolders = false }: { readonly trailing?: ReactNode; readonly supportsAdditionalFolders?: boolean } = {}) {
  // The machine picker talks to the host; a toolbar rendered without one (tests, previews) shows only this machine.
  const hostClient = useOptionalHostClient();
  if (hostClient) {
    setGoat2RefsClient(hostClient);
    return <NewThreadToolbarWithHost trailing={trailing} supportsAdditionalFolders={supportsAdditionalFolders} />;
  }
  return <NewThreadToolbarContent hasHostClient={false} hasMachinePicker={false} trailing={trailing} supportsAdditionalFolders={supportsAdditionalFolders} />;
}
