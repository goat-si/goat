import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
// P3-T project script terminals, run side: v1's ProjectScriptsControl and script shortcuts for the open thread's
// project, over the run logic in projectScriptRun.ts (which lists every GOAT 2 difference). docs/PROVENANCE.md
// "P3-T project scripts".
import type { EnvironmentId, ProjectScript } from "@goat2/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import type { EnvironmentProject } from "@goat2/client-runtime/state/models";
import { useEffect, useEffectEvent, useState, useSyncExternalStore } from "react";
import type { MachineProjectsFeed, ProjectsFeed } from "../../../../host/client.ts";
import { useClient, useHostSelector, useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import {
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
  isWorktreeCardNotReady,
} from "../../../../host/threadCwd.ts";
import { useHostProjects } from "../../../../host/useHostProjects.ts";
import { localizeHostError } from "../../../../i18n/hostErrors";
import { useWebT } from "../../../../i18n/index.ts";
import { LAST_INVOKED_SCRIPT_BY_PROJECT_KEY, LastInvokedScriptByProjectSchema } from "../../../components/ChatView.logic";
import ProjectScriptsControl from "../../../components/ProjectScriptsControl";
import { useLocalStorage } from "../../../hooks/useLocalStorage";
import { isTerminalFocused } from "../../../lib/terminalFocus";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { getResolvedKeybindings, hasBlockingShortcutOverlay } from "../keybindingsStore";
import { projectScriptActions, remoteProjectScriptActions } from "../projectScriptActions";
import {
  projectScriptForShortcut, projectScriptRunErrors, runProjectScriptInDrawer,
  scriptRunCwd, setProjectScriptRunError, threadProjectScriptsOf, threadRefOf, type ThreadProjectScripts,
} from "./projectScriptRun";

/** The owning machine's projects for a thread on another machine (watchProjects with machine; the host reads them there
 * while host_status.remoteProjects says so); null for a thread on this machine. */
export function useMachineProjects(machine: MachineRef | null): MachineProjectsFeed | null {
  const client = useOptionalHostClient();
  const nodeId = machine?.nodeId ?? null;
  const name = machine?.name ?? "";
  const [feed, setFeed] = useState<{ readonly nodeId: string; readonly feed: MachineProjectsFeed } | null>(null);
  // ratchet-allow react-effect-hooks -- watches the owning machine's projects feed on the host (one subscription per machine in HostClient) while this thread's machine stays the same.
  useEffect(() => (client === null || nodeId === null
    ? undefined
    : client.watchProjects((next) => setFeed({ nodeId, feed: next }), { nodeId, name })), [client, nodeId, name]);
  if (nodeId === null) return null;
  return feed?.nodeId === nodeId ? feed.feed : PENDING_MACHINE_PROJECTS;
}

const PENDING_MACHINE_PROJECTS: MachineProjectsFeed = { state: "pending", projects: [], unavailable: null };

/** The thread's project and scripts: this host's projects, or for a thread on another machine that machine's own
 * (its card's projectId and folder name the owner's project), with the relay's state. */
export function useThreadProjectScripts(threadId: string | null, cwd?: string | null): ThreadProjectScripts & { readonly remote: MachineProjectsFeed | null } {
  const machine = useRemoteThreadMachine(threadId);
  const card = useHostSelector((snapshot) => (threadId === null ? undefined : findThreadCard(snapshot.state.cards, threadId)));
  const projects = useHostProjects();
  const remote = useMachineProjects(machine);
  return { ...threadProjectScriptsOf(card?.projectId, remote ?? projects, card?.engine.cwd ?? cwd), remote };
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
  const machine = useRemoteThreadMachine(threadId);
  const state = useSyncExternalStore(client?.subscribe ?? noSubscribe, () => {
    if (client === null || threadId === null) return "none";
    const card = findThreadCard(client.getSnapshot().state.cards, threadId);
    if (isLegacyWorktreeCard(card) || isWorktreeCardNotReady(card)) return "blocked";
    if (cwd) return "cwd";
    return card?.projectId ? `project:${card.projectId}` : "none";
  });
  const projectId = state.startsWith("project:") ? state.slice("project:".length) : null;
  const localFeed = useSyncExternalStore(
    (onChange) => subscribeProjectFeed(client, machine ? null : projectId, onChange),
    () => readProjectFeed(client),
    () => NO_PROJECTS,
  );
  const remoteFeed = useMachineProjects(projectId ? machine : null);
  if (state === "blocked") return null;
  if (cwd) return cwd;
  return threadProjectScriptsOf(projectId, remoteFeed ?? localFeed).project?.workspaceRoot || null;
}

const NO_PROJECTS: ProjectsFeed = { projects: [], unavailable: null };
const noSubscribe = () => () => {};
// The last replayed feed per host client while a thread watches it. The last watcher leaving drops it, so a drawer
// mounted later starts from no projects until watchProjects replays, as each mount did with its own state.
const projectFeeds = new WeakMap<object, ProjectsFeed>();
const projectFeedWatchers = new WeakMap<object, number>();

function readProjectFeed(client: object | null): ProjectsFeed {
  if (client === null) return NO_PROJECTS;
  return projectFeeds.get(client) ?? NO_PROJECTS;
}

function subscribeProjectFeed(
  client: { watchProjects: (cb: (feed: ProjectsFeed) => void) => () => void } | null,
  projectId: string | null,
  onChange: () => void,
): () => void {
  if (client === null || projectId === null) return () => {};
  projectFeedWatchers.set(client, (projectFeedWatchers.get(client) ?? 0) + 1);
  const stop = client.watchProjects((feed) => {
    projectFeeds.set(client, feed);
    onChange();
  });
  return () => {
    stop();
    const left = (projectFeedWatchers.get(client) ?? 1) - 1;
    if (left > 0) {
      projectFeedWatchers.set(client, left);
      return;
    }
    projectFeedWatchers.delete(client);
    projectFeeds.delete(client);
  };
}

/** The thread's run action and its last-run memory (v1 useChatTerminalActions runProjectScript +
 * lastInvokedScriptByProjectId). A thread without a folder runs in its project's root (v1 targetCwd). */
export function useProjectScriptRunner(threadId: string | null, cwd: string | null) {
  const client = useClient();
  const writeDisabledReason = useHostSelector((snapshot) =>
    threadId === null ? null : effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).disabledReason);
  const [lastInvokedScriptByProjectId, setLastInvokedScriptByProjectId] = useLocalStorage(
    LAST_INVOKED_SCRIPT_BY_PROJECT_KEY,
    {},
    LastInvokedScriptByProjectSchema,
  );
  // A thread on another machine runs the script there: the drawer's terminal frames go to the thread's machine
  // (REMOTE_THREAD_OPS terminal_open owner), in the owner's folder for the thread.
  const run = threadId === null ? null : (script: ProjectScript, project: EnvironmentProject) => {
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
 * A thread on another machine shows that machine's scripts and runs them there; changing them is refused here
 * (update_project names no machine). While the connected host or that machine is too old to read its projects, or the
 * read failed, one status line says why and nothing runs; nothing shows until the first answer.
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
  const { project, inProject, scripts, unavailable, remote } = useThreadProjectScripts(threadId, cwd);
  const client = useClient();
  const feed = useHostProjects();
  const t = useWebT();
  const actions = machine
    ? remoteProjectScriptActions(machine)
    : projectScriptActions(client, feed.projects.find((p) => p.id === project?.id), feed.projects, unavailable);
  const { run, lastInvokedScriptByProjectId } = useProjectScriptRunner(threadId, cwd);
  if (machine && remote && remote.state !== "live") {
    if (remote.state === "pending") return null;
    const reason = remote.state === "host_outdated"
      ? t("rightPanel.remoteScriptsHostOutdated", { machine: machine.name.trim() || machine.nodeId })
      : localizeHostError(remote.unavailable ?? "") ?? remote.unavailable;
    return <div className="mx-2 my-1 text-xs text-muted-foreground" role="status" data-remote-project-scripts={remote.state}>{reason}</div>;
  }
  if (!inProject || (project === null && (machine !== null || unavailable === null))) return null;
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
