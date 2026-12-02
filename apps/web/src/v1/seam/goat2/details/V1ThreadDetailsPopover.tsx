// Started-thread adaptation of v1 ThreadDetailsPanel.tsx:90-100, 165-278, ThreadDetailsCard.tsx:193-216, and
// ChatView.tsx:3295-3308, 3370. Values are read only after the popover opens.
import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import { ProjectId, ThreadId } from "@goat/contracts";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { ThreadCard } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { BranchToolbar } from "../../../components/BranchToolbar";
import GitActionsControl from "../../../components/GitActionsControl";
import ProjectScriptsControl from "../../../components/ProjectScriptsControl";
import type { ProjectScriptActionResult } from "../../../components/projectScriptEditor";
import { PanelLayoutControls } from "../../../components/chat/PanelLayoutControls";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { OpenInPicker } from "../../../components/chat/OpenInPicker";
import { ComputerUseHistorySection } from "../../../components/chat/ComputerUseHistorySection";
import { ThreadAutomationsPanel } from "../../../components/chat/ThreadAutomationsPanel";
import { Popover, PopoverCreateHandle, PopoverPopup } from "../../../components/ui/popover";
import { useRightPanelStore } from "../../../rightPanelStore";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { useProject, useProjects } from "../../../state/entities";
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useThreadComposerHandleRef } from "../../composerHandleContext";
import { useDesktopAvailableEditors } from "../../state/shell";
import { V1Boundary } from "../../V1Boundary";
import { GOAT2_ENVIRONMENT_ID, GOAT2_ENVIRONMENT_LABEL } from "../environment";
import { useResolvedKeybindings } from "../keybindingsStore";
import { GOAT2_SCRATCH_PROJECT_ID } from "../newThreadDraft";
import { GOAT2_SCRIPTS_UNAVAILABLE } from "../NewThreadCanvas";
import { openThreadPullRequest, rightPanelThreadRef, useThreadRightPanel } from "../rightPanel/rightPanelActions";
import { ThreadProjectScriptsControl } from "../terminal/projectScripts";
import { useThreadTerminalDrawer } from "../terminal/terminalDrawerState";
import { ComputerUseAppsSection } from "./ComputerUseAppsSection";

const noop = () => {};
const refused = async (): Promise<ProjectScriptActionResult> => AsyncResult.failure(Cause.fail(new Error(GOAT2_SCRIPTS_UNAVAILABLE)));

const ThreadDetailsCloseContext = createContext<() => void>(noop);

/** Closes the enclosing thread details (`≡`) popover after a navigation or panel-opening action. */
export function useCloseThreadDetails(): () => void {
  return useContext(ThreadDetailsCloseContext);
}

/**
 * The host project a started thread works in, by its folder, for a card without projectId (threads started before
 * start_thread carried projectId, C5-22 / P5-W goat2 0f9c7ad; a card with one uses it, as v1 reads thread.projectId,
 * ThreadDetailsPanel.tsx:90-100): the host project whose folder is the thread's cwd or holds it (the deepest one). None
 * means v1's "No project". Limit: a worktree outside its project's folder matches no project.
 */
export function projectOfFolder(cwd: string, projects: ReadonlyArray<EnvironmentProject>): EnvironmentProject | null {
  if (cwd === "") return null;
  let best: EnvironmentProject | null = null;
  for (const project of projects) {
    if (project.id === GOAT2_SCRATCH_PROJECT_ID) continue;
    const root = project.workspaceRoot.replace(/\/+$/, "");
    if (root === "" || (cwd !== root && !cwd.startsWith(root + "/"))) continue;
    if (best === null || root.length > best.workspaceRoot.replace(/\/+$/, "").length) best = project;
  }
  return best;
}

function Details({ card, threadId, agents, onClose }: { card: ThreadCard; threadId: string; agents?: ReactNode; onClose: () => void }) {
  const id = ThreadId.make(threadId);
  const client = useOptionalHostClient();
  const composerHandleRef = useThreadComposerHandleRef(threadId);
  const keybindings = useResolvedKeybindings();
  const { editors: availableEditors } = useDesktopAvailableEditors();
  const projects = useProjects();
  const byFolder = card.projectId == null ? projectOfFolder(card.engine.cwd, projects) : null;
  const projectId = ProjectId.make(card.projectId ?? byFolder?.id ?? GOAT2_SCRATCH_PROJECT_ID);
  const project = useProject(scopeProjectRef(GOAT2_ENVIRONMENT_ID, projectId));
  const offersGit = projectId !== GOAT2_SCRATCH_PROJECT_ID && !!card.engine.cwd;
  const worktreePath = card.workspace?.worktreePath ?? card.engine.cwd;
  const envMode: "worktree" | "local" = card.workspace?.worktreePath ? "worktree" : "local";
  const toolbar = {
    environmentId: GOAT2_ENVIRONMENT_ID, threadId: id, projectId,
    worktreePath, isServerThread: true, showGitControls: offersGit,
    envLocked: true, envMode, onEnvModeChange: noop,
    startFromOrigin: false, onStartFromOriginChange: noop,
    onComposerFocusRequest: () => composerHandleRef.current?.focusAtEnd(),
    availableEnvironments: [{ environmentId: GOAT2_ENVIRONMENT_ID, projectId, label: GOAT2_ENVIRONMENT_LABEL, isPrimary: true, machine: "laptop" as const }],
  };
  return <div data-thread-details-card="" className="dropdown-glass isolate max-h-[min(calc(100dvh-6.5rem),calc(var(--available-height,100dvh)-1rem))] overflow-x-hidden overflow-y-auto rounded-2xl">
    <ThreadDetailsSection headingId="thread-details-workspace-heading" title="Workspace" separated={false} showHeading={false}>
      {project ? <BranchToolbar layout="panel" panelSection="workspace" {...toolbar} /> :
        <div aria-label="Loading workspace" className="mx-2 my-2 h-5 w-32 animate-pulse rounded bg-muted" />}
      <OpenInPicker keybindings={keybindings} environmentId={GOAT2_ENVIRONMENT_ID}
        availableEditors={availableEditors} openInCwd={card.engine.cwd} enableShortcut={availableEditors.length > 0} displayMode="panel" />
      {project && offersGit && (client ? (
        <AppAtomRegistryProvider>
          <ThreadProjectScriptsControl threadId={threadId} cwd={card.engine.cwd} displayMode="panel" />
        </AppAtomRegistryProvider>
      ) : (
        <ProjectScriptsControl environmentId={GOAT2_ENVIRONMENT_ID} displayMode="panel"
          scripts={project.scripts} preferredScriptId={null} onRunScript={undefined} onAddScript={refused}
          onUpdateScript={refused} onDeleteScript={refused} />
      ))}
    </ThreadDetailsSection>
    {offersGit && <ThreadDetailsSection headingId="thread-details-version-control-heading" title="Version Control" showHeading={false}>
      {project ? <BranchToolbar layout="panel" panelSection="branch" {...toolbar} /> :
        <div aria-label="Loading version control" className="mx-2 my-2 h-5 w-32 animate-pulse rounded bg-muted" />}
      <GitActionsControl displayMode="panel" compact={false} gitCwd={card.engine.cwd} workspaceMutationId={null}
        activeThreadRef={{ environmentId: GOAT2_ENVIRONMENT_ID, threadId: id }}
        onOpenChanges={() => {
          useRightPanelStore.getState().open(rightPanelThreadRef(threadId), "diff");
          onClose();
        }}
        onOpenPullRequest={(summary) => {
          openThreadPullRequest(threadId, summary);
          onClose();
        }} />
    </ThreadDetailsSection>}
    <ComputerUseAppsSection threadId={threadId} />
    <ComputerUseHistorySection environmentId={GOAT2_ENVIRONMENT_ID} threadId={id} hideWithoutPermission />
    {/* PRD part3/sidebar.md: Workspace -> Version Control -> input history -> Agents (Lineage, P3-A's slot) -> Automations
        at the very bottom ("≡ 맨 아래 Automations"); v1 ThreadDetailsPanel.tsx:262-274 drew Automations before Lineage. */}
    {agents}
    <ThreadAutomationsPanel environmentId={GOAT2_ENVIRONMENT_ID} threadId={id} />
  </div>;
}

export function V1ThreadDetailsPopover({ threadId, card, agents }: {
  threadId: string; card: ThreadCard; cards: Readonly<Record<string, ThreadCard>>; agents?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [headerAnchor, setHeaderAnchor] = useState<HTMLElement | null>(null);
  const handle = useMemo(() => PopoverCreateHandle(), []);
  const terminalDrawer = useThreadTerminalDrawer(threadId, card.engine.cwd);
  const rightPanel = useThreadRightPanel(threadId);
  const [prevRightPanelOpen, setPrevRightPanelOpen] = useState(rightPanel.open);
  if (rightPanel.open !== prevRightPanelOpen) {
    setPrevRightPanelOpen(rightPanel.open);
    if (rightPanel.open && open) setOpen(false);
  }
  const close = () => setOpen(false);
  const attachAnchorHost = (element: HTMLSpanElement | null) => {
    if (!element) return;
    const header = element.closest<HTMLElement>("[data-chat-header]") ?? null;
    setHeaderAnchor((prev) => (prev === header ? prev : header));
  };
  return <V1Boundary data-thread-details-toggle="" style={{ display: "flex", alignItems: "center" }}>
    <span ref={attachAnchorHost} style={{ display: "contents" }}>
      <Popover handle={handle} open={open} onOpenChange={setOpen}>
        <PanelLayoutControls showThreadPanelControl showTerminalControl={false} showRightPanelControl={false}
          terminalAvailable={terminalDrawer.available} terminalOpen={terminalDrawer.open}
          terminalShortcutLabel={terminalDrawer.shortcutLabel}
          threadPanelOpen={open} threadPanelPresentation="popover" threadPanelPopoverHandle={handle}
          threadPanelShortcutLabel={null} rightPanelAvailable rightPanelOpen={rightPanel.open}
          rightPanelShortcutLabel={null}
          onToggleTerminal={terminalDrawer.toggle}
          onToggleThreadPanel={() => setOpen((prev) => !prev)}
          onToggleRightPanel={rightPanel.toggle} />
        {/* The popup has a 1px border on each side; its card is 320px wide. Anchored to [data-chat-header]
            like v1 ChatView.tsx:3370 / ThreadDetailsCard.tsx:201-209 so it drops flush with the right edge. */}
        <PopoverPopup
          role="dialog"
          aria-label="Thread details"
          className="w-[322px] max-w-[calc(100vw-2rem)]"
          anchor={headerAnchor ?? undefined}
          align="end"
          alignOffset={headerAnchor ? 12 : 0}
          side="bottom"
          sideOffset={headerAnchor ? 4 : 6}
          collisionAvoidance={{ side: "shift", align: "shift", fallbackAxisSide: "none" }}
          padding="none"
        >
          {open && (
            <ThreadDetailsCloseContext.Provider value={close}>
              <div data-thread-details-panel="popover">
                <Details card={card} threadId={threadId} agents={agents} onClose={close} />
              </div>
            </ThreadDetailsCloseContext.Provider>
          )}
        </PopoverPopup>
      </Popover>
    </span>
  </V1Boundary>;
}
