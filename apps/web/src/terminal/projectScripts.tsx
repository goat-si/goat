import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import type { ProjectScript } from "@goat2/contracts";
import { cardFolderOf, type MachineRef } from "@goat2/contracts-rs";
import type { EnvironmentProject } from "@goat2/client/runtime/state/models";
import { useEffect, useState, useSyncExternalStore } from "react";
import type { MachineProjectsFeed, ProjectsFeed } from "@goat2/client";
import { useCardsSelector, useClient, useOptionalHostClient } from "../host/HostProvider.tsx";
import { findThreadCard } from "../host/threadIdentity.ts";
import {
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
  isWorktreeCardNotReady,
} from "../host/threadCwd.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import { LAST_INVOKED_SCRIPT_BY_PROJECT_KEY, LastInvokedScriptByProjectSchema } from "../components/ChatView.logic";
import { useLocalStorage } from "../hooks/useLocalStorage";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { isTerminalFocused } from "../lib/terminalFocus";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../terminalUiStateStore";
import { getResolvedKeybindings, hasBlockingShortcutOverlay } from "../keybindingsStore";
import {
  projectScriptForShortcut, projectScriptRunErrors, runProjectScriptInDrawer,
  scriptRunCwd, setProjectScriptRunError, threadProjectScriptsOf, threadRefOf, type ThreadProjectScripts,
} from "./projectScriptRun";

/** Watch projects on the owning machine for remote threads. Local threads use the host feed. */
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

/** Resolve the card's project ID and folder on the thread's owning machine. */
export function useThreadProjectScripts(threadId: string | null, cwd?: string | null): ThreadProjectScripts & { readonly remote: MachineProjectsFeed | null } {
  const machine = useRemoteThreadMachine(threadId);
  const card = useCardsSelector((snapshot) => (threadId === null ? undefined : findThreadCard(snapshot.state.cards, threadId)));
  const projects = useHostProjects();
  const remote = useMachineProjects(machine);
  return { ...threadProjectScriptsOf(card?.projectId, remote ?? projects, (card && cardFolderOf(card)) || cwd), remote };
}

export function useProjectScriptRunError(threadId: string | null) {
  const error = useSyncExternalStore(projectScriptRunErrors.subscribe, () => (threadId === null ? null : projectScriptRunErrors.get(threadId)));
  return { error, dismiss: () => { if (threadId !== null) setProjectScriptRunError(threadId, null); } };
}

/** Subscribe to the project root only as a fallback for a missing cwd. Block unready worktrees even with a cwd. */
export function useThreadTerminalCwd(threadId: string | null, cwd: string | null): string | null {
  const client = useOptionalHostClient();
  const machine = useRemoteThreadMachine(threadId);
  const state = useSyncExternalStore(client ? cardsSubscribeOf(client) : noSubscribe, () => {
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

export function useProjectScriptRunner(threadId: string | null, cwd: string | null) {
  const client = useClient();
  const writeDisabledReason = useCardsSelector((snapshot) =>
    threadId === null ? null : effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).disabledReason);
  const [lastInvokedScriptByProjectId, setLastInvokedScriptByProjectId] = useLocalStorage(
    LAST_INVOKED_SCRIPT_BY_PROJECT_KEY,
    {},
    LastInvokedScriptByProjectSchema,
  );
  // terminal_open routes to the thread's machine, so use the owner's folder.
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
  useWindowListener("keydown", (event) => {
    if (!run || !project || event.defaultPrevented || (!event.metaKey && !event.ctrlKey && (event.isComposing || event.keyCode === 229))) return;
    if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]")) return;
    if (hasBlockingShortcutOverlay()) return;
    const script = projectScriptForShortcut(event, scripts, getResolvedKeybindings(), { terminalFocus: isTerminalFocused(), terminalOpen });
    if (!script) return;
    event.preventDefault();
    event.stopPropagation();
    run(script, project);
  }, { capture: true });
}
