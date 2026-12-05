// GOAT 2 seam (lane F, owner new-thread brief part 1 slice 2): the new thread's v1 BranchToolbar (components/BranchToolbar.tsx,
// lifted verbatim), with the props v1 ChatView gives a draft (ChatView.tsx:3929-3972 @916b5ccc1b2). GOAT 2 has one machine
// (the primary environment, so v1 shows no machine picker), no SSH destinations and no clones. The draft's workspace
// (local / new worktree, ref, start from origin) lives in the new-thread draft (newThreadDraft.ts) and goes out as
// start_thread's workspaceStrategy. GOAT 2 difference: v1 offers workspace modes only for a git project
// (offersWorkspaceModes, BranchToolbar.logic.ts:77); GOAT 2 cannot tell a git folder until the host lists refs
// (lane C list_refs), so every chosen project offers them and the host's answer says when it cannot.
import { EnvironmentId, ProjectId } from "@goat/contracts";
import { BranchToolbar } from "../../components/BranchToolbar";
import { BranchToolbarBranchSelector } from "../../components/BranchToolbarBranchSelector";
import { ComposerSurface } from "../../components/chat/ComposerSurface";
import type { EnvironmentOption } from "../../components/BranchToolbar.logic";
import type { DraftId } from "../composerDraftStore";
import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "./environment";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, chooseNewThreadEnvMode, listedProjects, newThreadProject, setNewThreadWorkspace, useNewThreadDraft } from "./newThreadDraft";
import type { ThreadId } from "@goat/contracts";
import { NewThreadMachinePicker } from "./NewThreadMachinePicker";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { setGoat2RefsClient } from "../state/vcs";
import { useWebT } from "../../../i18n/index.ts";

export function NewThreadToolbar() {
  const draft = useNewThreadDraft();
  const t = useWebT();
  // The machine picker talks to the host; a toolbar rendered without one (tests, previews) shows only this machine.
  const hostClient = useOptionalHostClient();
  if (hostClient) setGoat2RefsClient(hostClient);
  const project = newThreadProject(draft);
  const missingProject = draft.projectId !== GOAT2_SCRATCH_PROJECT_ID && draft.hostProjects.some((p) =>
    !p.archivedAt && !p.deletedAt && (draft.projectId === p.id || (draft.projectId === null && project.id === GOAT2_SCRATCH_PROJECT_ID)),
  ) && (draft.projectId === null || !listedProjects().some((p) => p.id === draft.projectId));
  const environments: ReadonlyArray<EnvironmentOption> = [
    { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(project.id), label: GOAT2_ENVIRONMENT_LABEL, isPrimary: true, machine: "laptop" },
  ];
  return (
    <div data-new-thread-toolbar="" className="pointer-events-auto">
      <ComposerSurface.ContextStrip className="flex-wrap gap-1 text-xs font-normal text-foreground/70 dark:text-muted-foreground">
      {hostClient ? <NewThreadMachinePicker /> : null}
      {draft.machine ? project.id !== GOAT2_SCRATCH_PROJECT_ID ? <><label className="text-xs text-muted-foreground">{t("newThread.workspaceLabel")} <select aria-label={t("newThread.workspaceLabel")} value={draft.workspace.envMode} onChange={(event) => chooseNewThreadEnvMode(event.target.value as "local" | "worktree")} className="rounded border bg-background px-1 py-0.5 text-foreground"><option value="local">{t("newThread.currentWorkspace")}</option><option value="worktree" disabled={!draft.worktreeProjectIds.includes(project.id)}>{t("newThread.newWorktree")}</option></select></label>{draft.workspace.envMode === "worktree" ? <BranchToolbarBranchSelector
        environmentId={EnvironmentId.make(draft.machine.nodeId)}
        threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
        draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
        envLocked={false}
        effectiveEnvModeOverride="worktree"
        startFromOrigin={draft.workspace.startFromOrigin}
        onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
        className="min-w-0 flex-initial"
      /> : null}</> : null : missingProject ? (
        <span role="status" className="text-sm text-muted-foreground">{t("newThread.projectDetailsUnavailable")}</span>
      ) : <div className="contents [&>[data-slot=composer-context-strip]]:contents [&>[data-slot=composer-context-strip]]:before:hidden"><BranchToolbar
        environmentId={GOAT2_ENVIRONMENT_ID}
        threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
        projectId={project.id}
        worktreePath={null}
        isServerThread={false}
        showGitControls={!draft.machine && project.id !== GOAT2_SCRATCH_PROJECT_ID}
        draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
        envMode={draft.workspace.envMode}
        onEnvModeChange={chooseNewThreadEnvMode}
        startFromOrigin={draft.workspace.startFromOrigin}
        onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
        envLocked={false}
        availableEnvironments={environments}
      /></div>}
      </ComposerSurface.ContextStrip>
    </div>
  );
}
