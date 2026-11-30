// GOAT 2 seam (lane F, owner new-thread brief part 1 slice 2): the new thread's v1 canvas and details card. v1 wraps the
// chat in ChatCanvas (ThreadFindProvider.tsx:18) and floats ThreadDetailsPanel in it (ChatView.tsx:4011-4092 @916b5ccc1b2):
// the workspace row (BranchToolbar panel layout), Open in, the project's scripts with Add project script, and Select ref.
// Props are v1's for a draft; GOAT 2 has one machine, no editors list from the host and no project scripts command yet
// (lane P5-P), so running, adding, editing or deleting a script answers with that reason in v1's own result shape.
// The header's thread panel control (NewThreadDetailsToggle.tsx) shows, hides or (narrow canvas) opens it as a popover.
// GOAT 2 differences: only the new thread is wrapped in the canvas (a started thread's timeline keeps its current layout
// until the details card lands for started threads); the composer stays centred in the pane (v1 wraps it in
// .chat-composer-lane, which moves it beside an inline card).
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { ProjectId, type ThreadId } from "@goat/contracts";
import { useEffect, type ReactNode } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { useDesktopAvailableEditors } from "../state/shell";
import { setGoat2RefsClient } from "../state/vcs";
import { NEW_THREAD_DETAILS_HANDLE, newThreadDetailsAnchor, setNewThreadDetailsPresentation } from "./newThreadDetails";
import { ChatCanvas } from "../../components/chat/ChatCanvas";
import { ThreadDetailsPanel } from "../../components/chat/ThreadDetailsPanel";
import type { EnvironmentOption } from "../../components/BranchToolbar.logic";
import type { ProjectScriptActionResult } from "../../components/projectScriptEditor";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import type { DraftId } from "../composerDraftStore";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "./environment";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, chooseNewThreadEnvMode, newThreadProject, setNewThreadWorkspace, setNewWorktreesStartFromOrigin, useNewThreadDraft } from "./newThreadDraft";

/** Why scripts cannot run or change yet (the host has no project scripts command). */
export const GOAT2_SCRIPTS_UNAVAILABLE = "Project scripts are not available yet: the projects module is not on this host yet";
const refused = async (): Promise<ProjectScriptActionResult> => AsyncResult.failure(Cause.fail(new Error(GOAT2_SCRIPTS_UNAVAILABLE)));
const NO_MACHINES: readonly never[] = [];

export function NewThreadCanvas({ children }: { readonly children: ReactNode }) {
  const { editors: availableEditors } = useDesktopAvailableEditors();
  // The toolbar's ref reads (list_refs) go through this window's host client. Set during render on purpose: the
  // picker's first read is a child effect, which runs before any effect of this component; the assignment is idempotent.
  const hostClient = useOptionalHostClient();
  setGoat2RefsClient(hostClient);
  // The host's newWorktreesStartFromOrigin (lane C b48ce06) for New worktree. No host, no answer yet or a refused feed
  // (null) means v1's default, on; so does leaving: a value from an earlier mount never carries over to the next one.
  useEffect(() => {
    setNewWorktreesStartFromOrigin(undefined);
    const stop = hostClient?.watchSettings((settings) => setNewWorktreesStartFromOrigin(settings?.newWorktreesStartFromOrigin));
    return () => {
      stop?.();
      setNewWorktreesStartFromOrigin(undefined);
    };
  }, [hostClient]);
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  const isProject = project.id !== GOAT2_SCRATCH_PROJECT_ID;
  const environments: ReadonlyArray<EnvironmentOption> = [
    { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(project.id), label: GOAT2_ENVIRONMENT_LABEL, isPrimary: true, machine: "laptop" },
  ];
  return (
    <V1Boundary data-new-thread-canvas="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
      <ChatCanvas composerOverlayElement={null}>
        {children}
        <ThreadDetailsPanel
          anchor={newThreadDetailsAnchor}
          handle={NEW_THREAD_DETAILS_HANDLE}
          onPresentationChange={setNewThreadDetailsPresentation}
          environmentId={GOAT2_ENVIRONMENT_ID}
          threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
          projectId={project.id}
          worktreePath={null}
          isServerThread={false}
          draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
          activeProjectName={project.title}
          activeProjectScripts={isProject ? project.scripts : undefined}
          preferredScriptId={null}
          keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
          availableEditors={availableEditors}
          showOpenInPicker={isProject}
          openInShortcutEnabled={isProject && availableEditors.length > 0}
          gitCwd={isProject ? project.workspaceRoot : null}
          isGitRepo={isProject}
          offersWorkspaceModes={isProject}
          envLocked={false}
          availableEnvironments={environments}
          environmentsWithoutProject={NO_MACHINES}
          onEnvModeChange={chooseNewThreadEnvMode}
          envMode={draft.workspace.envMode}
          startFromOrigin={draft.workspace.startFromOrigin}
          onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
          onComposerFocusRequest={() => {}}
          onRunProjectScript={() => {}}
          onAddProjectScript={refused}
          onUpdateProjectScript={refused}
          onDeleteProjectScript={refused}
        />
      </ChatCanvas>
    </V1Boundary>
  );
}
