// P3-T project script terminals, run side: v1's ProjectScriptsControl and script shortcuts for the open thread's
// project, over the run logic in projectScriptRun.ts (which lists every GOAT 2 difference). docs/PROVENANCE.md
// "P3-T project scripts".
import type { EnvironmentId, ProjectScript } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useEffectEvent, useSyncExternalStore } from "react";
import { useClient, useHostSelector } from "../../../../host/HostProvider.tsx";
import { useHostProjects } from "../../../../host/useHostProjects.ts";
import { LAST_INVOKED_SCRIPT_BY_PROJECT_KEY, LastInvokedScriptByProjectSchema } from "../../../components/ChatView.logic";
import ProjectScriptsControl, { type ProjectScriptActionResult } from "../../../components/ProjectScriptsControl";
import { useLocalStorage } from "../../../hooks/useLocalStorage";
import { isTerminalFocused } from "../../../lib/terminalFocus";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  CANNOT_CHANGE_PROJECT_ACTIONS, projectScriptForShortcut, projectScriptRunErrors, runProjectScriptInDrawer, scriptKeybindings,
  setProjectScriptRunError, threadProjectScriptsOf, threadRefOf, type ThreadProjectScripts,
} from "./projectScriptRun";

export function useThreadProjectScripts(threadId: string | null): ThreadProjectScripts {
  const projectId = useHostSelector((snapshot) => (threadId === null ? null : snapshot.state.cards[threadId]?.projectId));
  return threadProjectScriptsOf(projectId, useHostProjects());
}

export function useProjectScriptRunError(threadId: string | null) {
  const error = useSyncExternalStore(projectScriptRunErrors.subscribe, () => (threadId === null ? null : projectScriptRunErrors.get(threadId)));
  return { error, dismiss: () => { if (threadId !== null) setProjectScriptRunError(threadId, null); } };
}

/** The thread's run action and its last-run memory (v1 useChatTerminalActions runProjectScript +
 * lastInvokedScriptByProjectId). run is null when the thread has no folder (v1: no terminal for it). */
export function useProjectScriptRunner(threadId: string | null, cwd: string | null) {
  const client = useClient();
  const [lastInvokedScriptByProjectId, setLastInvokedScriptByProjectId] = useLocalStorage(
    LAST_INVOKED_SCRIPT_BY_PROJECT_KEY,
    {},
    LastInvokedScriptByProjectSchema,
  );
  const run = threadId === null || !cwd ? null : (script: ProjectScript, projectId: string) => {
    setLastInvokedScriptByProjectId((current) =>
      current[projectId as keyof typeof current] === script.id ? current : { ...current, [projectId]: script.id });
    setProjectScriptRunError(threadId, null);
    void runProjectScriptInDrawer({ client, threadId, cwd, script }).then((error) => {
      if (error !== null) setProjectScriptRunError(threadId, error);
    });
  };
  return { run, lastInvokedScriptByProjectId: lastInvokedScriptByProjectId as Readonly<Record<string, string>> };
}

/** script.<id>.run shortcuts for the open thread's project (v1 ChatView.tsx:2823-2828). */
export function useProjectScriptShortcuts(threadId: string | null, cwd: string | null) {
  const { project, scripts } = useThreadProjectScripts(threadId);
  const { run } = useProjectScriptRunner(threadId, cwd);
  const terminalOpen = useTerminalUiStateStore((state) =>
    threadId === null ? false : selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRefOf(threadId)).terminalOpen);
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!run || !project || event.defaultPrevented || event.isComposing) return;
    if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]")) return;
    const script = projectScriptForShortcut(event, scripts, scriptKeybindings, { terminalFocus: isTerminalFocused(), terminalOpen });
    if (!script) return;
    event.preventDefault();
    event.stopPropagation();
    run(script, project.id);
  });
  useEffect(() => {
    const listener = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, []);
}

const fail = (message: string): Promise<ProjectScriptActionResult> =>
  Promise.resolve(AsyncResult.failure(Cause.fail(new Error(message))) as ProjectScriptActionResult);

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
  const { project, inProject, scripts, unavailable } = useThreadProjectScripts(threadId);
  const { run, lastInvokedScriptByProjectId } = useProjectScriptRunner(threadId, cwd);
  // While the host does not serve projects the scripts are unknown; changes are refused with its reason.
  const refused = unavailable ?? CANNOT_CHANGE_PROJECT_ACTIONS;
  if (!inProject || (project === null && unavailable === null)) return null;
  return (
    <ProjectScriptsControl
      environmentId={GOAT2_ENVIRONMENT_ID as EnvironmentId}
      displayMode={displayMode}
      scripts={scripts}
      preferredScriptId={project ? (lastInvokedScriptByProjectId[project.id] ?? null) : null}
      onRunScript={run && project ? (script) => run(script, project.id) : undefined}
      onAddScript={() => fail(refused)}
      onUpdateScript={() => fail(refused)}
      onDeleteScript={() => fail(refused)}
    />
  );
}
