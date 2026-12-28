import { useWebLocale, webT } from "./i18n/index";
// GOAT 2 seam (lane F, owner new-thread brief part 1 slice 2): the new thread's v1 canvas and details card. v1 wraps the
// chat in ChatCanvas (ThreadFindProvider.tsx:18) and floats ThreadDetailsPanel in it (ChatView.tsx:4011-4092 @916b5ccc1b2):
// the workspace row (BranchToolbar panel layout), Open in, the project's scripts with Add project script, and Select ref.
// Props are v1's for a draft; GOAT 2 has one machine and no editors list from the host. Script edits use update_project.
// The header's thread panel control (NewThreadDetailsToggle.tsx) shows, hides or (narrow canvas) opens it as a popover.
// GOAT 2 difference: the composer remains normal-flow rather than an overlay. The draft keeps its hero and composer
// centered in the full canvas; started threads consume ChatCanvas's lane insets to clear an inline card.
import { ProjectId, type ThreadId } from "@goat2/contracts";
import { useEffect, type ReactNode } from "react";
import { useCloudDraft } from "./cloud-agents/cloudDraftStore.ts";
import { useOptionalHostClient } from "./host/HostProvider.tsx";
import { NEW_THREAD_COMPOSER } from "./threads/mainComposer.ts";
import { projectScriptActions } from "./projectScriptActions";
import { useThreadComposerHandleRef } from "./composerHandleContext";
import { useDesktopAvailableEditors } from "./state/shell";
import { setGoat2RefsClient } from "./state/vcs";
import { NEW_THREAD_DETAILS_HANDLE, newThreadDetailsAnchor, setNewThreadDetailsPresentation } from "./newThreadDetails";
import { ChatCanvas } from "./components/chat/ChatCanvas";
import { ThreadDetailsPanel } from "./components/chat/ThreadDetailsPanel";
import { toastManager } from "./components/ui/toast";
import type { EnvironmentOption } from "./components/BranchToolbar.logic";
import type { DraftId } from "./composerDraftStore";
import { V1Boundary } from "./V1Boundary";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "./environment";
import { useResolvedKeybindings } from "./keybindingsStore";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, chooseNewThreadEnvMode, newThreadProject, setNewThreadWorkspace, setNewWorktreesStartFromOrigin, useNewThreadDraft } from "./newThreadDraft";
import "./motion/microMotion.css";

const NO_MACHINES: readonly never[] = [];

export function NewThreadCanvas({ children }: { readonly children: ReactNode }) {
  const { editors: availableEditors } = useDesktopAvailableEditors();
  const keybindings = useResolvedKeybindings();
  const composerHandleRef = useThreadComposerHandleRef(NEW_THREAD_COMPOSER);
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
  const locale = useWebLocale();
  const draft = useNewThreadDraft();
  const inCloud = useCloudDraft().target !== null;
  const project = newThreadProject(draft);
  const isProject = draft.machine === null && project.id !== GOAT2_SCRATCH_PROJECT_ID;
  const actions = projectScriptActions(hostClient, draft.hostProjects.find((p) => p.id === project.id), draft.hostProjects, draft.projectsUnavailable);
  const environments: ReadonlyArray<EnvironmentOption> = [
    { environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(project.id), label: localMachineLabel(undefined, locale), isPrimary: true, machine: "laptop" },
  ];
  return (
    <V1Boundary data-new-thread-canvas="" data-goat-view-enter="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
      <ChatCanvas composerOverlayElement={null}>
        {children}
        {!draft.machine && !inCloud && <ThreadDetailsPanel
          anchor={newThreadDetailsAnchor}
          handle={NEW_THREAD_DETAILS_HANDLE}
          onPresentationChange={setNewThreadDetailsPresentation}
          environmentId={GOAT2_ENVIRONMENT_ID}
          threadId={GOAT2_NEW_THREAD_DRAFT_ID as ThreadId}
          projectId={project.id}
          worktreePath={null}
          isServerThread={false}
          draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
          activeProjectName={draft.namedWorkspace?.name ?? project.title}
          activeProjectScripts={isProject ? project.scripts : undefined}
          preferredScriptId={null}
          keybindings={keybindings}
          availableEditors={availableEditors}
          showOpenInPicker={isProject}
          openInShortcutEnabled={isProject && availableEditors.length > 0}
          gitCwd={isProject ? project.workspaceRoot : null}
          isGitRepo={isProject}
          offersWorkspaceModes={isProject && !draft.namedWorkspace}
          envLocked={draft.namedWorkspace !== null}
          availableEnvironments={environments}
          environmentsWithoutProject={NO_MACHINES}
          onEnvModeChange={chooseNewThreadEnvMode}
          envMode={draft.workspace.envMode}
          startFromOrigin={draft.workspace.startFromOrigin}
          onStartFromOriginChange={(startFromOrigin) => setNewThreadWorkspace({ startFromOrigin })}
          onComposerFocusRequest={() => composerHandleRef.current?.focusAtEnd()}
          onRunProjectScript={(script) => {
            // New-thread drafts have no started thread or terminal drawer yet (ThreadMode mounts V1ThreadTerminal only
            // once a thread exists): inform the user and focus the composer instead of silently ignoring the click.
            toastManager.add({
              type: "info",
              title: webT("rightPanel.startThreadToRun", { name: script.name }),
              description: webT("rightPanel.startThreadScriptHelp"),
            });
            composerHandleRef.current?.focusAtEnd();
          }}
          onAddProjectScript={actions.add}
          onUpdateProjectScript={actions.update}
          onDeleteProjectScript={actions.delete}
        />}
      </ChatCanvas>
    </V1Boundary>
  );
}
