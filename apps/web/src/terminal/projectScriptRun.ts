// The host cannot tell us whether the shell is idle, so reusing a terminal could send a command to a busy process.
// Each run gets a new tab. The registry opens one terminal at a time, so runs queue per thread.
// terminal_open validates cwd and sets GOAT_PROJECT_ROOT and GOAT_WORKTREE_PATH on the host.
import type { KeybindingCommand, ProjectScript, ResolvedKeybindingsConfig } from "@goat2/contracts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { EnvironmentProject } from "@goat2/client/runtime/state/models";
import type { HostClient } from "../host/client.ts";
import { isElectron } from "../electronEnv";
import { resolveChatShortcutCommand } from "../keybindings";
import { focusTerminal } from "../lib/terminalFocus";
import { projectScriptIdFromCommand } from "../projectScripts";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { threadTerminals, type ThreadTerminals } from "../state/threadTerminals";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { getResolvedKeybindings } from "../keybindingsStore";
import { environmentProjectsOf } from "../sidebar/sidebarProjects";
import { projectScriptTerminalInput } from "./projectScriptInput";
import "../i18n/groups/drawerView.ts";
import { webT } from "../i18n/index.ts";

/** v1 useChatTerminalActions.ts:45-46. */
export const SCRIPT_TERMINAL_GRID = { cols: 120, rows: 30 };

/** v1 projectScriptEditor.tsx:240, the editor's own words for a connection that cannot change project actions. */
export const CANNOT_CHANGE_PROJECT_ACTIONS = "This connection cannot change project actions.";

export const threadRefOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

export const scriptRunCwd = (cwd: string | null | undefined, project: Pick<EnvironmentProject, "workspaceRoot">): string =>
  cwd || project.workspaceRoot;

export interface ThreadProjectScripts {
  /** The thread's project as v1 reads it; null for a thread without one, or while the host does not serve it. */
  readonly project: EnvironmentProject | null;
  /** Whether the thread belongs to a project at all (its card names one), served or not. */
  readonly inProject: boolean;
  readonly scripts: ReadonlyArray<ProjectScript>;
  /** The host's reason for refusing the projects feed, or null once served. */
  readonly unavailable: string | null;
}

const NO_SCRIPTS: ReadonlyArray<ProjectScript> = [];

/** The deepest host project whose workspaceRoot equals or contains cwd (mirrors V1ThreadDetailsPopover.projectOfFolder). */
function projectOfCwd(cwd: string | null | undefined, projects: ReadonlyArray<EnvironmentProject>): EnvironmentProject | null {
  if (!cwd) return null;
  let best: EnvironmentProject | null = null;
  for (const project of projects) {
    const root = project.workspaceRoot.replace(/\/+$/, "");
    if (root === "" || (cwd !== root && !cwd.startsWith(root + "/"))) continue;
    if (best === null || root.length > best.workspaceRoot.replace(/\/+$/, "").length) best = project;
  }
  return best;
}

export function threadProjectScriptsOf(
  projectId: string | null | undefined,
  feed: { readonly projects: Parameters<typeof environmentProjectsOf>[0]; readonly unavailable: string | null },
  cwd?: string | null,
): ThreadProjectScripts {
  const projects = environmentProjectsOf(feed.projects);
  if (projectId) {
    const project = projects.find((entry) => entry.id === projectId) ?? null;
    return { project, inProject: true, scripts: project?.scripts ?? NO_SCRIPTS, unavailable: feed.unavailable };
  }
  const byFolder = projectOfCwd(cwd, projects);
  if (byFolder !== null) {
    return { project: byFolder, inProject: true, scripts: byFolder.scripts, unavailable: feed.unavailable };
  }
  return { project: null, inProject: false, scripts: NO_SCRIPTS, unavailable: feed.unavailable };
}

// A failed run, per thread (v1 setThreadError): shown by the thread's terminal mount until the next run or a dismiss.
export const MAX_RUN_ERRORS = 64;
const runErrors = new Map<string, string>();
const runErrorListeners = new Set<() => void>();
export function setProjectScriptRunError(threadId: string, error: string | null) {
  if ((runErrors.get(threadId) ?? null) === error) return;
  if (error === null) {
    runErrors.delete(threadId);
  } else {
    runErrors.delete(threadId);
    runErrors.set(threadId, error);
    while (runErrors.size > MAX_RUN_ERRORS) {
      const oldest = runErrors.keys().next().value;
      if (oldest === undefined) break;
      runErrors.delete(oldest);
    }
  }
  for (const listener of runErrorListeners) listener();
}
export const projectScriptRunErrors = {
  get: (threadId: string): string | null => runErrors.get(threadId) ?? null,
  subscribe: (listener: () => void) => {
    runErrorListeners.add(listener);
    return () => { runErrorListeners.delete(listener); };
  },
};

/** Send the command with v1's leading space for shells that omit such lines from history.
 * Return null once sent, or the failure message. */
export function runProjectScriptInDrawer(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly cwd: string;
  readonly script: Pick<ProjectScript, "name" | "command">;
}): Promise<string | null> {
  const registry = threadTerminals(input.client, input.threadId);
  // The drawer may be closed (not mounted): the run holds the registry itself until the drawer has taken the terminal.
  // It holds it from the start, also while it waits for an earlier run, so the list stays in.
  const release = registry.acquire();
  const run = (runQueues.get(registry) ?? Promise.resolve()).then(() => runNow(registry, input));
  const settled = run.finally(() => {
    // The drawer acquires in the commit that mounts it; release waits a microtask after that (threadTerminals acquire).
    queueMicrotask(release);
  });
  runQueues.set(registry, settled.then(() => undefined, () => undefined));
  return settled;
}

const runQueues = new WeakMap<ThreadTerminals, Promise<void>>();

async function runNow(registry: ThreadTerminals, input: Parameters<typeof runProjectScriptInDrawer>[0]): Promise<string | null> {
  const { client, threadId, cwd, script } = input;
  const failed = webT("drawerView.scriptFailed", { name: script.name });
  if (!(await registry.ready())) return registry.getState().listError ?? failed;
  const threadRef = threadRefOf(threadId);
  const terminal = await registry.launch(cwd, "drawer", ({ terminalId }) => {
    // The drawer opens with the terminal already placed (v1: opening it empty would claim the default terminal id).
    useTerminalUiStateStore.getState().newTerminal(threadRef, terminalId);
    focusTerminal(threadRef, terminalId);
  }, SCRIPT_TERMINAL_GRID, { queue: true });
  if (!terminal) return registry.getState().errors.drawer ?? failed;
  try {
    await client.writeTerminal(terminal.terminalId, projectScriptTerminalInput(script.command), { threadId });
  } catch (failure) {
    const error = failure instanceof Error ? failure.message : failed;
    registry.reportError("drawer", error);
    return error;
  }
  return null;
}

/** The script a key event runs (v1 useChatShortcuts resolveChatShortcutCommand + ChatView fallback), or null. */
export function projectScriptForShortcut(
  event: Parameters<typeof resolveChatShortcutCommand>[0],
  scripts: ReadonlyArray<ProjectScript>,
  keybindings: ResolvedKeybindingsConfig,
  context: { terminalFocus: boolean; terminalOpen: boolean },
  platform?: string,
): ProjectScript | null {
  const command: KeybindingCommand | null = resolveChatShortcutCommand(event, getResolvedKeybindings(), keybindings, {
    context: { ...context, isDesktop: isElectron, isWeb: !isElectron, editableFocus: false },
    ...(platform === undefined ? {} : { platform }),
  });
  const scriptId = command === null ? null : projectScriptIdFromCommand(command);
  return scriptId === null ? null : (scripts.find((script) => script.id === scriptId) ?? null);
}
