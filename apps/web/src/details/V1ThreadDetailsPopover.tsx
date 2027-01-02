import { useWebLocale, useWebT, webT } from "../i18n/index.ts";
import { effectiveThreadCwd, effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { DeferredPreviewSessionStack } from "../preview-sessions/deferredPreviewSessionStack.ts";
import { AgentScreenCardsToggle } from "../preview-sessions/AgentScreenCardsToggle.tsx";
import { usePreviewSessionStack } from "../preview-sessions/previewSessionStackStore.ts";
import { StageModeRail, StageModeSurface } from "../preview-sessions/stageModeSurfaces.ts";
// The header toggle and canvas card share the anchor, handle, presentation and panel visibility.
import { createContext, useContext, useRef, useState, type ComponentProps, type ReactNode, type RefObject } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { EnvironmentId, ProjectId, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { cardFolderOf, type ThreadCard } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { BranchToolbar } from "../components/BranchToolbar";
import type { EnvironmentOption } from "../components/BranchToolbar.logic";
import GitActionsControl from "../components/GitActionsControl";
import ProjectScriptsControl from "../components/ProjectScriptsControl";
import type { ProjectScriptActionResult } from "../projectScriptEditorModel";
import { ChatCanvas } from "../components/chat/ChatCanvas";
import { ThreadDetailsCard } from "../components/chat/ThreadDetailsCard";
import { useNowMinute } from "../hooks/useNowMinute";
import { ThreadDetailsSection } from "../components/chat/ThreadDetailsSection";
import { THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS } from "../components/chat/threadDetailsPanelStyles";
import { OpenInPicker } from "../components/chat/OpenInPicker";
import { FolderIcon, GitBranchIcon, SquareMenuIcon } from "../components/solar";
import { ComputerUseHistorySection } from "../components/chat/ComputerUseHistorySection";
import { ThreadDetailsTelemetryStrip } from "../components/chat/ThreadDetailsTelemetry";
import { resolveThreadDetailsQuota } from "./threadDetailsQuota.ts";
import { useFleetUsageFeed } from "../usage/useFleetUsageFeed.ts";
import type { ThreadAutomationsPanelProps } from "../components/chat/ThreadAutomationsPanel";
import { PopoverCreateHandle, PopoverTrigger } from "../components/ui/popover";
import { Toggle } from "../components/ui/toggle";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import type { ThreadPanelPresentation } from "../rightPanelLayout";
import { selectThreadPanelOpen, useRightPanelStore } from "../rightPanelStore";
import { useDiffPanelStore } from "../diffPanelStore";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { useChangesScopeStore } from "../state/review";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import { useThreadComposerHandleRef } from "../composerHandleContext";
import { useDesktopAvailableEditors } from "../state/shell";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "../environment";
import { useResolvedKeybindings } from "../keybindingsStore";
import { GOAT2_SCRATCH_PROJECT_ID, listedProjects, useNewThreadDraft } from "../newThreadDraft";
import type { GitStatusSnapshot } from "../forge/V1GitActionsControl";
import { V1ThreadPrChip } from "../forge/V1ThreadPrChip";
import { openThreadPullRequest, rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { ThreadProjectScriptsControl } from "../terminal/ThreadProjectScriptsControl";
import type { ComputerUseAppsSection } from "./ComputerUseAppsSection";
import { RemoteRunContextRow } from "./RemoteRunContextRow";
import type { ThreadServersRow } from "../project-servers/ThreadServersRow";
import { useHostStatusFlag } from "../host/hostStatusFlag";
import type { RemoteWorktreeRemove } from "./RemoteWorktreeRemove";
import { MoveToProjectRow } from "../threads/MoveToProjectRow";
import { threadMayMove } from "../sidebar/threadMenu";
import { threadOffersWorktreeHandoff, useWorktreeHandoffFeedback, WorktreeHandoff } from "../threads/WorktreeHandoff";
import { useNavigate } from "../npm-shims/tanstack-react-router";

const noop = () => {};
const refused = async (): Promise<ProjectScriptActionResult> => AsyncResult.failure(Cause.fail(new Error(webT("rightPanel.actionsUnavailable"))));

const DeferredThreadAutomationsPanel = deferredSurface<ThreadAutomationsPanelProps>(
  () => import("../components/chat/ThreadAutomationsPanel").then((m) => m.ThreadAutomationsPanel),
  { failed: () => null },
);

/** It shows nothing before the host has said that it lists apps, so nothing stands in for it while it loads. */
const DeferredComputerUseAppsSection = deferredSurface<ComponentProps<typeof ComputerUseAppsSection>>(
  () => import("./ComputerUseAppsSection").then((m) => m.ComputerUseAppsSection),
  { failed: () => null },
);

const DeferredRemoteWorktreeRemove = deferredSurface<ComponentProps<typeof RemoteWorktreeRemove>>(
  () => import("./RemoteWorktreeRemove").then((m) => m.RemoteWorktreeRemove),
  {
    pending: ({ children }) => <>{children({ action: null, notice: null })}</>,
    failed: ({ children }) => <>{children({ action: null, notice: null })}</>,
  },
);

const DeferredThreadServersRow = deferredSurface<ComponentProps<typeof ThreadServersRow>>(
  () => import("../project-servers/ThreadServersRow").then((m) => m.ThreadServersRow),
  { failed: () => null },
);

interface StartedThreadDetailsContextValue {
  readonly anchor: RefObject<Element | null>;
  readonly handle: ReturnType<typeof PopoverCreateHandle>;
  readonly presentation: ThreadPanelPresentation;
  readonly onPresentationChange: (presentation: ThreadPanelPresentation) => void;
}

const StartedThreadDetailsContext = createContext<StartedThreadDetailsContextValue | null>(null);
const ThreadDetailsCloseContext = createContext<() => void>(noop);

function startedThreadRef(threadId: string): ScopedThreadRef {
  return { environmentId: GOAT2_ENVIRONMENT_ID, threadId: ThreadId.make(threadId) };
}

/** v1 chat/useRightPanelActions.ts:135-144 @ 916b5ccc1b2: Changes from the details card shows the branch comparison the
 * card's row counts. GOAT 2's Thread scope (useChangesScopeStore) overrides any selection, so it is cleared too. */
function openChangesFromThreadPanel(threadId: string) {
  const ref = rightPanelThreadRef(threadId);
  useChangesScopeStore.getState().setThreadScope(scopedThreadKey(ref), false);
  useDiffPanelStore.getState().selectGitScope(ref, "branch");
  useRightPanelStore.getState().open(ref, "diff");
}

/** The run-context environment of a thread on another machine: that machine, never this host's primary one. */
function remoteEnvironment(machine: { readonly nodeId: string; readonly name: string }): EnvironmentOption {
  return { environmentId: EnvironmentId.make(machine.nodeId), projectId: null, label: machine.name.trim() || machine.nodeId, isPrimary: false, machine: "server" };
}

function closeStartedThreadPopover(threadId: string) {
  useRightPanelStore.getState().setThreadPanelOpen(startedThreadRef(threadId), "popover", false);
}

function projectsForFeed(_feed: ReturnType<typeof useNewThreadDraft>["hostProjects"]) {
  // The feed argument makes project decoding reactive when a previously missing project arrives.
  return listedProjects();
}

/** ChatView's shared started-thread details state, above both ThreadFrame's header and main slots. */
export function V1StartedThreadDetailsProvider({ children }: { readonly children: ReactNode }) {
  const anchor = useRef<Element | null>(null);
  const [handle] = useState(PopoverCreateHandle);
  const [presentation, setPresentation] = useState<ThreadPanelPresentation>("inline");
  return <StartedThreadDetailsContext value={{ anchor, handle, presentation, onPresentationChange: setPresentation }}>
    {children}
  </StartedThreadDetailsContext>;
}

function useStartedThreadDetails(): StartedThreadDetailsContextValue {
  const value = useContext(StartedThreadDetailsContext);
  if (!value) throw new Error("Started thread details require V1StartedThreadDetailsProvider.");
  return value;
}

/** Closes the transient details popup after navigation; v1 preserves the inline card. */
export function useCloseThreadDetails(): () => void {
  return useContext(ThreadDetailsCloseContext);
}

/** For older cards without projectId, use the deepest project containing cwd.
 * A worktree outside all project folders has no match. */
export function projectOfFolder<Project extends { readonly id: string; readonly workspaceRoot: string }>(
  cwd: string,
  projects: ReadonlyArray<Project>,
): Project | null {
  if (cwd === "") return null;
  let best: Project | null = null;
  for (const project of projects) {
    if (project.id === GOAT2_SCRATCH_PROJECT_ID) continue;
    const root = project.workspaceRoot.replace(/\/+$/, "");
    if (root === "" || (cwd !== root && !cwd.startsWith(root + "/"))) continue;
    if (best === null || root.length > best.workspaceRoot.replace(/\/+$/, "").length) best = project;
  }
  return best;
}

function StartedThreadTelemetryActive({ card, showMachineLoad }: { readonly card: ThreadCard; readonly showMachineLoad: boolean }) {
  const entries = useProviderEntries();
  const feed = useProviderFeed();
  const fleetUsage = useFleetUsageFeed(card.machine != null);
  const now = Date.parse(`${useNowMinute()}:00Z`);
  const quota = resolveThreadDetailsQuota({ card, entries, feed, fleetUsage, now });
  return <ThreadDetailsTelemetryStrip
    quotaWindows={quota.windows}
    quotaSummary={quota.summary}
    quotaAccountLabel={quota.accountLabel}
    savedAccountEntries={card.machine == null && feed?.status === "live" ? entries : null}
    machineNodeId={card.machine?.nodeId ?? null}
    showMachineLoad={showMachineLoad}
    now={now}
  />;
}

function StartedThreadTelemetry({ card, density }: { readonly card: ThreadCard; readonly density: "full" | "compact" | "essential" }) {
  if (density === "essential") return null;
  return <StartedThreadTelemetryActive card={card} showMachineLoad={density === "full"} />;
}

function CompactAgentsLink({ threadId }: { threadId: string }) {
  const t = useWebT();
  const close = useCloseThreadDetails();
  return <button type="button" className="min-h-8 w-full rounded-md px-2 text-start text-xs hover:bg-accent"
    aria-label={t("lineage.openAgentsAria")} onClick={() => { useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId)); close(); }}>{t("agents.surfaceAria")}</button>;
}

function Details({ card, threadId, agents, density, stamp }: {
  readonly card: ThreadCard;
  readonly threadId: string;
  readonly agents?: ReactNode;
  readonly density: "full" | "compact" | "essential";
  readonly stamp?: ReactNode;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const id = ThreadId.make(threadId);
  const client = useOptionalHostClient();
  const servesProjectServers = useHostStatusFlag(client, (host) => host.projectServers?.()) === true;
  const navigate = useNavigate();
  const composerHandleRef = useThreadComposerHandleRef(threadId);
  const keybindings = useResolvedKeybindings();
  const { editors: availableEditors } = useDesktopAvailableEditors();
  const { hostProjects, projectsUnavailable } = useNewThreadDraft();
  const projects = projectsForFeed(hostProjects);
  const [gitSnapshot, setGitSnapshot] = useState<GitStatusSnapshot | null>(null);
  const byFolder = !card.machine && card.projectId == null ? projectOfFolder(cardFolderOf(card), projects) : null;
  const projectId = ProjectId.make(card.projectId ?? byFolder?.id ?? GOAT2_SCRATCH_PROJECT_ID);
  const project = card.machine ? null : (projects.find((item) => item.id === projectId) ?? null);
  const writable = effectiveWritableThreadCwd(card);
  const offersGit = card.machine != null || !!effectiveThreadCwd(card) || !!writable.disabledReason;
  const worktreePath = card.workspace?.mode === "worktree" ? card.workspace.worktreePath : null;
  const workspacePath = effectiveThreadCwd(card);
  const currentScope = `${threadId}\u0000${effectiveThreadCwd(card)}`;
  const showBranch = !card.machine && project && gitSnapshot?.scope === currentScope && gitSnapshot.enabled && !gitSnapshot.pending && !gitSnapshot.error && gitSnapshot.status?.isRepo;
  const statusBranch = gitSnapshot?.scope === currentScope && gitSnapshot.enabled && !gitSnapshot.pending && !gitSnapshot.error && gitSnapshot.status?.isRepo ? gitSnapshot.status.refName : null;
  // Show the remote card's branch even if the Git status read is slow or fails.
  const branchName = statusBranch ?? (card.machine ? (card.workspace?.branch ?? null) : null);
  const envMode: "worktree" | "local" = worktreePath ? "worktree" : "local";
  const toolbar = {
    environmentId: GOAT2_ENVIRONMENT_ID, threadId: id, projectId,
    worktreePath, isServerThread: true, showGitControls: offersGit,
    envLocked: true, envMode, onEnvModeChange: noop,
    startFromOrigin: false, onStartFromOriginChange: noop,
    onComposerFocusRequest: () => composerHandleRef.current?.focusAtEnd(),
    availableEnvironments: [{ environmentId: GOAT2_ENVIRONMENT_ID, projectId, label: localMachineLabel(undefined, locale), isPrimary: true, machine: "laptop" as const }],
  };
  // v1 shows another environment's thread with that environment as its run context (ThreadDetailsPanel.tsx:166-189
  // @ 916b5ccc1b2): its machine and workspace mode, "Worktree · <machine>", the worktree path on hover. GOAT 2: removing
  // that worktree is a quiet trailing icon in the row (owner 2026-12-07), its refusal a compact line under it.
  const remoteRow = (action?: ReactNode, notice?: ReactNode) => card.machine ? (
    <RemoteRunContextRow environment={remoteEnvironment(card.machine)} envMode={card.workspace?.mode === "worktree" ? "worktree" : envMode} worktreePath={worktreePath}
      workspaceRoot={card.workspace?.root || workspacePath || ""} action={action} notice={notice} />
  ) : null;
  const openProjectSettings = !card.machine && project ? (hash?: string) => { void navigate({ to: "/settings/projects", search: { projectId: project.id }, ...(hash ? { hash } : {}) }); } : undefined;
  return <>
    <ThreadDetailsSection headingId="thread-details-workspace-heading" title={t("details.workspace")} separated={false} showHeading={false}>
      {density === "full" ? (card.machine ? (
        worktreePath && client
          ? <DeferredRemoteWorktreeRemove client={client} threadId={card.id} machine={card.machine} path={worktreePath}>{({ action, notice }) => remoteRow(action, notice)}</DeferredRemoteWorktreeRemove>
          : remoteRow()
      ) : project ? <BranchToolbar layout="panel" panelSection="workspace" {...toolbar} /> :
        <div><div className={`${THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS} flex h-auto items-center break-all`}><FolderIcon className="mr-2 size-4 shrink-0 text-muted-foreground" aria-hidden />{workspacePath || writable.disabledReason || t("details.workspaceUnavailable")}</div><div className="mx-2 my-2 text-xs text-muted-foreground">{projectsUnavailable ? t("details.projectUnavailableWithReason", { reason: projectsUnavailable }) : t("details.projectUnavailable")}</div></div>) : null}
      {!!card.engine.additionalWorkspaceRoots?.length && <div className="mx-2 my-2 text-xs">
        <div className="text-muted-foreground">{t("newThread.folders.list")}</div>
        <ul className="mt-1 space-y-1">
          {card.engine.additionalWorkspaceRoots.map((path) => <li key={path} className="break-all">{path}</li>)}
        </ul>
      </div>}
      {density !== "essential" && !card.machine ? <OpenInPicker keybindings={keybindings} environmentId={GOAT2_ENVIRONMENT_ID}
        availableEditors={availableEditors} openInCwd={effectiveThreadCwd(card)} enableShortcut={availableEditors.length > 0} displayMode="panel" /> : null}
      {!card.machine && project && offersGit && (writable.disabledReason ? (
        <div className="mx-2 my-1 text-xs text-muted-foreground" role="status">{writable.disabledReason}</div>
      ) : client ? (
        <AppAtomRegistryProvider>
          <ThreadProjectScriptsControl threadId={threadId} cwd={writable.cwd} displayMode="panel" />
        </AppAtomRegistryProvider>
      ) : (
        <ProjectScriptsControl environmentId={GOAT2_ENVIRONMENT_ID} displayMode="panel"
          scripts={project.scripts} preferredScriptId={null} onRunScript={undefined} onAddScript={refused}
          onUpdateScript={refused} onDeleteScript={refused} />
      ))}
      {servesProjectServers && client && project && openProjectSettings ? <DeferredThreadServersRow client={client} projectId={project.id} onOpen={openProjectSettings} /> : null}
      {/* A thread on another machine: that machine's project scripts, read there and run in the thread's forwarded
          terminal; the control says why when they cannot be read (terminal/projectScripts.tsx). */}
      {card.machine && client ? (
        <AppAtomRegistryProvider>
          <ThreadProjectScriptsControl threadId={threadId} cwd={writable.cwd} displayMode="panel" />
        </AppAtomRegistryProvider>
      ) : null}
      {/* A thread still in its workspace's own folder can move to a worktree of its own (handoff_worktree). */}
      {density !== "essential" && client && threadOffersWorktreeHandoff(card) ? (
        <WorktreeHandoff key={threadId} threadId={threadId} command={(body) => client.command(body)}
          onComplete={(result) => useWorktreeHandoffFeedback.getState().show(threadId, result)} />
      ) : null}
      {density !== "essential" && client && threadMayMove(card) ? <MoveToProjectRow key={"move-" + threadId} client={client} card={card} /> : null}
    </ThreadDetailsSection>
    {offersGit && <ThreadDetailsSection headingId="thread-details-version-control-heading" title={t("details.versionControl")} showHeading={false} separated={density === "full"}>
      {/* A thread on another machine gets the same controls: the host sends its git, diff and PR frames to the machine
       * that owns the thread (remoteThreadOps.ts OWNER), as v1 asked the thread's own environment. */}
      <div className="[&:has([data-thread-pr-chip])_[data-thread-details-pr-rows]]:hidden [&:has([data-thread-pr-chip])_[data-git-pr-row]]:hidden">
      {/* Linked PRs read on their own, also without a usable folder (v1 ThreadDetailsPanel.tsx:96-104,226-231). */}
      {/* GOAT 1's PR rows (ThreadDetailsThreadPrRows.tsx), not the compact chip (lane goat2_pr_presentation_parity S6). */}
      <V1ThreadPrChip layout="rows" threadId={threadId} cwd={effectiveThreadCwd(card)} onOpenPullRequest={(summary) => openThreadPullRequest(threadId, summary)} />
      {writable.disabledReason ? (
        <div className="mx-2 my-1 text-xs text-muted-foreground" role="status">{writable.disabledReason}</div>
      ) : <>
      {showBranch ? <BranchToolbar layout="panel" panelSection="branch" {...toolbar} /> : branchName ? (
        // GOAT 2: v1 offers Git only inside a project, where the branch selector names the branch; a thread without one
        // keeps its branch visible in the selector's place, read-only.
        <div className={`${THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS} flex items-center`} data-thread-details-branch=""><GitBranchIcon className="mr-2 size-4 shrink-0 text-muted-foreground" aria-hidden /><span className="truncate">{branchName}</span></div>
      ) : null}
      <GitActionsControl displayMode="panel" branchToolbarVisible={!!showBranch} gitCwd={writable.cwd} workspaceMutationId={`${card.activeRunId ?? card.latestRunCompletedAt ?? ""}`}
        onStatusChange={setGitSnapshot}
        onOpenProjectSettings={openProjectSettings && (() => openProjectSettings())}
        activeThreadRef={{ environmentId: GOAT2_ENVIRONMENT_ID, threadId: id }}
        onOpenChanges={() => openChangesFromThreadPanel(threadId)}
        onOpenPullRequest={(summary) => openThreadPullRequest(threadId, summary)} /></>}</div>
    </ThreadDetailsSection>}
    <StartedThreadTelemetry card={card} density={density} />
    {/* Computer-use grants and history live on the machine that runs the thread; this host has none for a remote one. */}
    {card.machine ? null : <><DeferredComputerUseAppsSection threadId={threadId} />
    <ComputerUseHistorySection environmentId={GOAT2_ENVIRONMENT_ID} threadId={id} hideWithoutPermission /></>}
    {/* PRD part3/sidebar.md: Workspace -> Version Control -> usage -> input history -> Agents -> Automations. */}
    {density === "full" ? agents : <CompactAgentsLink threadId={threadId} />}
    {density === "full" ? <DeferredThreadAutomationsPanel environmentId={GOAT2_ENVIRONMENT_ID} threadId={id} /> : null}
    {stamp ? <div className="mx-2 my-2 select-text overflow-x-auto text-xs text-muted-foreground" data-thread-build-info="">{stamp}</div> : null}
  </>;
}

export type ThreadDetailsDensity = "full" | "compact" | "essential";

interface StartedThreadDetailsProps {
  readonly threadId: string;
  readonly card: ThreadCard;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly agents?: ReactNode;
}

/** Reserve the details column while the card loads so the composer stays mounted
 * at its final width. Preview sessions wait for the card. Cloud sessions supply details directly. */
export function V1StartedThreadCanvas({ threadId, card, agents, children, stamp, details }: Omit<StartedThreadDetailsProps, "card" | "cards"> & { readonly cards?: StartedThreadDetailsProps["cards"]; readonly card: ThreadCard | null; readonly children: ReactNode; readonly stamp?: ReactNode; readonly details?: (density: ThreadDetailsDensity) => ReactNode }) {
  const { anchor, handle, presentation, onPresentationChange } = useStartedThreadDetails();
  const ref = startedThreadRef(threadId);
  const open = useRightPanelStore((state) => selectThreadPanelOpen(state.threadPanelVisibilityByThreadKey, ref, presentation));
  const stage = usePreviewSessionStack((state) => card !== null && state.stage[threadId] === true);
  // Keep the transcript mounted when the stage changes width. Hide floating cards
  // while the stage shows the same surfaces.
  return <V1Boundary data-started-thread-canvas="" data-stage-mode={stage ? "open" : undefined} style={{ display: "flex", flex: 1, flexDirection: "row", minHeight: 0 }}>
    <div data-stage-transcript-column="" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0 }}>
    {stage ? <StageModeRail threadId={threadId} /> : null}
    <ChatCanvas composerOverlayElement={null}>
      {card && !stage ? <DeferredPreviewSessionStack threadId={threadId} onOpenThread={(id) => window.dispatchEvent(new CustomEvent("goat2-open-find-thread", { detail: id }))} /> : null}
      {children}
      <ThreadDetailsCard threadRef={startedThreadRef(threadId)} anchor={anchor} handle={handle} onPresentationChange={onPresentationChange}>
        {(density) => details ? details(density) : card ? <ThreadDetailsCloseContext value={() => closeStartedThreadPopover(threadId)}>
          <Details card={card} threadId={threadId} agents={agents} density={density} stamp={stamp} />
        </ThreadDetailsCloseContext> : <div data-thread-details-pending="" aria-hidden="true" className="h-12" />}
      </ThreadDetailsCard>
    </ChatCanvas>
    </div>
    {stage ? <StageModeSurface threadId={threadId} /> : null}
  </V1Boundary>;
}

/** The header's ≡ control; the card itself lives inside V1StartedThreadCanvas, as in v1 ChatView. */
export function V1ThreadDetailsPopover({ threadId }: Pick<StartedThreadDetailsProps, "threadId"> & Partial<StartedThreadDetailsProps>) {
  const t = useWebT();
  const { anchor: anchorRef, handle, presentation } = useStartedThreadDetails();
  const threadRef = startedThreadRef(threadId);
  const open = useRightPanelStore((state) => selectThreadPanelOpen(state.threadPanelVisibilityByThreadKey, threadRef, presentation));
  const toggle = <Toggle className="relative shrink-0 [-webkit-app-region:no-drag]" pressed={open}
    onPressedChange={presentation === "popover" ? undefined : () => useRightPanelStore.getState().setThreadPanelOpen(threadRef, presentation, !open)}
    aria-label={t("details.togglePanel")} aria-expanded={open} variant="ghost" size="sm"><SquareMenuIcon className="size-4" /></Toggle>;
  return <V1Boundary data-thread-details-toggle="" style={{ display: "flex", alignItems: "center" }}>
    <AgentScreenCardsToggle threadId={threadId} />
    <span ref={(element) => { anchorRef.current = element?.closest("[data-chat-header]") ?? element; }} style={{ display: "contents" }}>
      <div className="flex h-full shrink-0 items-center gap-1 [-webkit-app-region:no-drag]" data-panel-layout-controls="">
        <Tooltip><TooltipTrigger render={<span className="flex shrink-0" />}>
          {presentation === "popover" ? <PopoverTrigger handle={handle} render={toggle} /> : toggle}
        </TooltipTrigger><TooltipPopup side="bottom">{t("details.toggle")}</TooltipPopup></Tooltip>
      </div>
    </span>
  </V1Boundary>;
}
