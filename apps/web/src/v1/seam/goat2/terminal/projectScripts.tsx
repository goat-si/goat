import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
// P3-T project script terminals, run side: v1's ProjectScriptsControl and script shortcuts for the open thread's
// project, over the run logic in projectScriptRun.ts (which lists every GOAT 2 difference). docs/PROVENANCE.md
// "P3-T project scripts".
import type { EnvironmentId, ProjectScript } from "@goat/contracts";
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { useEffect, useEffectEvent, useState, useSyncExternalStore } from "react";
import type { ProjectsFeed } from "../../../../host/client.ts";
import { useClient, useHostSelector, useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import {
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
  isWorktreeCardNotReady,
} from "../../../../host/threadCwd.ts";
import { useHostProjects } from "../../../../host/useHostProjects.ts";
import { LAST_INVOKED_SCRIPT_BY_PROJECT_KEY, LastInvokedScriptByProjectSchema } from "../../../components/ChatView.logic";
import ProjectScriptsControl from "../../../components/ProjectScriptsControl";
import { useLocalStorage } from "../../../hooks/useLocalStorage";
import { isTerminalFocused } from "../../../lib/terminalFocus";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { getResolvedKeybindings, hasBlockingShortcutOverlay } from "../keybindingsStore";
import { projectScriptActions } from "../projectScriptActions";
import {
  projectScriptForShortcut, projectScriptRunErrors, runProjectScriptInDrawer,
  scriptRunCwd, setProjectScriptRunError, threadProjectScriptsOf, threadRefOf, type ThreadProjectScripts,
} from "./projectScriptRun";

export function useThreadProjectScripts(threadId: string | null, cwd?: string | null): ThreadProjectScripts {
  const machine = useRemoteThreadMachine(threadId);
  const card = useHostSelector((snapshot) => (threadId === null ? undefined : snapshot.state.cards[threadId]));
  const projects = useHostProjects();
  return threadProjectScriptsOf(machine ? null : card?.projectId, projects, machine ? null : (card?.engine.cwd ?? cwd));
}

export function useProjectScriptRunError(threadId: string | null) {
  const error = useSyncExternalStore(projectScriptRunErrors.subscribe, () => (threadId === null ? null : projectScriptRunErrors.get(threadId)));
  return { error, dismiss: () => { if (threadId !== null) setProjectScriptRunError(threadId, null); } };
}

/** The folder the thread's terminals open in (v1 gitCwd = worktree path or project root, and a script run's targetCwd
 * becomes the drawer's launch folder): the thread's own, or its project's root for a thread without one; null without
 * either (v1 terminalAvailable = an active project). Works without a host (null, unless the thread has a folder) and
 * watches the projects feed only for a thread without a folder. */
export function useThreadTerminalCwd(threadId: string | null, cwd: string | null): string | null {
  const client = useOptionalHostClient();
  const state = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => {
    if (client === null || threadId === null) return "none";
    const card = findThreadCard(client.getSnapshot().state.cards, threadId);
    if (isLegacyWorktreeCard(card) || isWorktreeCardNotReady(card)) return "blocked";
    if (cwd) return "cwd";
    return card?.projectId && !card.machine ? `project:${card.projectId}` : "none";
  });
  const projectId = state.startsWith("project:") ? state.slice("project:".length) : null;
  const [feed, setFeed] = useState<ProjectsFeed>(NO_PROJECTS);
  useEffect(() => (client === null || projectId === null ? undefined : client.watchProjects(setFeed)), [client, projectId]);
  if (state === "blocked") return null;
  if (cwd) return cwd;
  return threadProjectScriptsOf(projectId, feed).project?.workspaceRoot || null;
}

const NO_PROJECTS: ProjectsFeed = { projects: [], unavailable: null };
const noSubscribe = () => () => {};

/** The thread's run action and its last-run memory (v1 useChatTerminalActions runProjectScript +
 * lastInvokedScriptByProjectId). A thread without a folder runs in its project's root (v1 targetCwd). */
export function useProjectScriptRunner(threadId: string | null, cwd: string | null) {
  const client = useClient();
  const machine = useRemoteThreadMachine(threadId);
  const writeDisabledReason = useHostSelector((snapshot) =>
    threadId === null ? null : effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).disabledReason);
  const [lastInvokedScriptByProjectId, setLastInvokedScriptByProjectId] = useLocalStorage(
    LAST_INVOKED_SCRIPT_BY_PROJECT_KEY,
    {},
    LastInvokedScriptByProjectSchema,
  );
  const run = threadId === null || machine !== null ? null : (script: ProjectScript, project: EnvironmentProject) => {
    if (writeDisabledReason !== null) {
      setProjectScriptRunError(threadId, writeDisabledReason);
      return;
    }
    const projectId = project.id;
    setLastInvokedScriptByProjectId((current) =>
      current[projectId as keyof typeof current] === script.id ? current : { ...current, [projectId]: script.id });
    setProjectScriptRunError(threadId, null);
    void runProjectScriptInDrawer({ client, threadId, cwd: scriptRunCwd(cwd, project), script }).then((error) => {
      if (error !== null) setProjectScriptRunError(threadId, error);
    });
  };
  return { run, lastInvokedScriptByProjectId: lastInvokedScriptByProjectId as Readonly<Record<string, string>> };
}

/** script.<id>.run shortcuts for the open thread's project (v1 ChatView.tsx:2823-2828). */
export function useProjectScriptShortcuts(threadId: string | null, cwd: string | null) {
  const { project, scripts } = useThreadProjectScripts(threadId, cwd);
  const { run } = useProjectScriptRunner(threadId, cwd);
  const terminalOpen = useTerminalUiStateStore((state) =>
    threadId === null ? false : selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRefOf(threadId)).terminalOpen);
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!run || !project || event.defaultPrevented || (!event.metaKey && !event.ctrlKey && (event.isComposing || event.keyCode === 229))) return;
    if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]")) return;
    if (hasBlockingShortcutOverlay()) return;
    const script = projectScriptForShortcut(event, scripts, getResolvedKeybindings(), { terminalFocus: isTerminalFocused(), terminalOpen });
    if (!script) return;
    event.preventDefault();
    event.stopPropagation();
    run(script, project);
  });
  useEffect(() => {
    const listener = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, []);
}

/**
 * v1's ProjectScriptsControl for the thread's project (ThreadDetailsPanel.tsx:203-214 passes it the project's scripts,
 * the last run script and the run / add / update / delete actions). Nothing for a thread outside a project, or one whose
 * project the host does not list (v1 passes no scripts without an active project). While the host refuses the projects
 * feed the control shows v1's no-scripts state ("Add project script") and a save shows the host's reason.
 * displayMode "panel" is v1's ≡ details row; "toolbar" is v1's header actions.
 */
export function ThreadProjectScriptsControl({ threadId, cwd, displayMode = "panel" }: {
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly displayMode?: "toolbar" | "panel";
}) {
  const machine = useRemoteThreadMachine(threadId);
  const writeDisabledReason = useHostSelector((snapshot) =>
    threadId === null ? null : effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).disabledReason);
  const { project, inProject, scripts, unavailable } = useThreadProjectScripts(threadId, cwd);
  const client = useClient();
  const feed = useHostProjects();
  const actions = projectScriptActions(client, feed.projects.find((p) => p.id === project?.id), feed.projects, unavailable);
  const { run, lastInvokedScriptByProjectId } = useProjectScriptRunner(threadId, cwd);
  if (machine || !inProject || (project === null && unavailable === null)) return null;
  if (writeDisabledReason !== null) {
    return <div className="mx-2 my-1 text-xs text-muted-foreground" role="status">{writeDisabledReason}</div>;
  }
  return (
    <ProjectScriptsControl
      environmentId={GOAT2_ENVIRONMENT_ID as EnvironmentId}
      displayMode={displayMode}
      scripts={scripts}
      preferredScriptId={project ? (lastInvokedScriptByProjectId[project.id] ?? null) : null}
      onRunScript={run && project ? (script) => run(script, project) : undefined}
      onAddScript={actions.add}
      onUpdateScript={actions.update}
      onDeleteScript={actions.delete}
    />
  );
}
