import { findThreadCard } from "../../../../host/threadIdentity";
// P3-T project script terminals, run side (PRD part3/sidebar.md row "스크립트 실행 터미널 | PersistentThreadTerminals.tsx:30 |
// 확정: 그대로. 'Add project script'로 만든 스크립트가 서랍 새 탭으로 열림").
// v1 @916b5ccc1b2 runs a project script in a drawer terminal and types the command into its shell
// (useChatTerminalActions.ts:194-305 runProjectScript, projectScriptTerminalInput), offers it from ProjectScriptsControl
// (lifted verbatim) and from script.<id>.run keybindings (ChatView.tsx:2823-2828 fallback, resolveChatShortcutCommand).
// GOAT 2 differences, each a seam here (docs/PROVENANCE.md "P3-T project scripts"):
// - The thread's project comes from the host's projects feed (subscribe_projects, decoded with v1's project shell like
//   the sidebar, sidebarProjects.ts) by the card's projectId; its scripts are the project's own (GOAT 2 has no
//   settings-level script defaults or overrides, so v1 resolveProjectScripts would return them unchanged).
// - Every run opens a new drawer terminal. v1 would reuse the active drawer terminal when it is idle: once the thread's
//   session list is known (ChatView.tsx:987 canReuseTerminal = known sessions not null), findReusableProjectScriptTerminal
//   picks it unless it runs a subprocess. GOAT 2 cannot tell whether a shell is busy (goat2-host reports no subprocess
//   state), so it always opens a new tab (PRD "서랍 새 탭으로 열림"; storeNewTerminal, SCRIPT_TERMINAL_COLS x ROWS 120x30).
// - Runs of one thread queue: a run started while another is still opening its terminal waits for it, so each run gets
//   its own terminal as in v1 (the registry opens one terminal at a time).
// - The terminal opens in the thread's folder (card engine.cwd; v1 gitCwd = worktree path or project root), or the
//   project's workspaceRoot for a thread without one (v1 useChatTerminalActions.ts:212), through the thread's terminal
//   registry (seam/state/threadTerminals.ts), so it is one host session that the drawer <-> panel move carries like any
//   other. The host checks the folder (terminal/service.rs check_cwd) and its refusal is reported.
// - v1 also sets GOAT_PROJECT_ROOT / GOAT_WORKTREE_PATH in the script's shell (projectScriptRuntimeEnv); goat2-host sets
//   them on every terminal_open from the thread's workspace (terminal/ws.rs), so the client sends no env.
// - A failed run shows one alert line under the chat (v1 setThreadError shows it in the thread's error banner).
// - Saving a script uses the project update command in projectScriptActions.ts.
import type { KeybindingCommand, ProjectScript, ResolvedKeybindingsConfig } from "@goat/contracts";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";
import { projectScriptTerminalInput } from "@goat/shared/projectScripts";
import type { HostClient } from "../../../../host/client.ts";
import { isElectron } from "../../../env";
import { resolveChatShortcutCommand } from "../../../keybindings";
import { focusTerminal } from "../../../lib/terminalFocus";
import { projectScriptIdFromCommand } from "../../../projectScripts";
import { useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { threadTerminals, type ThreadTerminals } from "../../state/threadTerminals";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { getResolvedKeybindings } from "../keybindingsStore";
import { environmentProjectsOf } from "../sidebar/sidebarProjects";
import { remoteSurfaceMessage } from "../remote/RemoteSurfaceNotice";

/** v1 useChatTerminalActions.ts:45-46. */
export const SCRIPT_TERMINAL_GRID = { cols: 120, rows: 30 };

/** v1 projectScriptEditor.tsx:240, the editor's own words for a connection that cannot change project actions. */
export const CANNOT_CHANGE_PROJECT_ACTIONS = "This connection cannot change project actions.";

export const threadRefOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

/** The folder a script runs in (v1 useChatTerminalActions.ts:212 targetCwd = gitCwd ?? activeProject.workspaceRoot):
 * the thread's folder, or its project's root for a thread without one. */
export const scriptRunCwd = (cwd: string | null | undefined, project: Pick<EnvironmentProject, "workspaceRoot">): string =>
  cwd || project.workspaceRoot;

export interface ThreadProjectScripts {
  /** The thread's project as v1 reads it; null for a thread without one, or while the host does not serve it. */
  readonly project: EnvironmentProject | null;
  /** Whether the thread belongs to a project at all (its card names one), served or not. */
  readonly inProject: boolean;
  readonly scripts: ReadonlyArray<ProjectScript>;
  /** The host's refusal of the projects feed (lane P5-P not landed): null once projects are served. */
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

/** The thread's project and its scripts (v1 ChatView activeProject + activeProjectScripts). */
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
const runErrors = new Map<string, string>();
const runErrorListeners = new Set<() => void>();
export function setProjectScriptRunError(threadId: string, error: string | null) {
  if ((runErrors.get(threadId) ?? null) === error) return;
  if (error === null) runErrors.delete(threadId);
  else runErrors.set(threadId, error);
  for (const listener of runErrorListeners) listener();
}
export const projectScriptRunErrors = {
  get: (threadId: string): string | null => runErrors.get(threadId) ?? null,
  subscribe: (listener: () => void) => {
    runErrorListeners.add(listener);
    return () => { runErrorListeners.delete(listener); };
  },
};

/**
 * Runs script in a new drawer terminal of the thread (v1 runProjectScript; GOAT 2 never reuses a shell, see above):
 * terminal_open in cwd, the terminal placed as a new drawer tab and focused, then the command typed into its shell with
 * v1's leading space (shell history skips it). A run waits for the thread's earlier runs. Resolves the failure message,
 * or null when the command was sent.
 */
export function runProjectScriptInDrawer(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly cwd: string;
  readonly script: Pick<ProjectScript, "name" | "command">;
}): Promise<string | null> {
  const machine = findThreadCard(input.client.getSnapshot().state.cards, input.threadId)?.machine;
  if (machine) return Promise.resolve(remoteSurfaceMessage("Terminal", machine));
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
  const failed = `Failed to run script "${script.name}".`;
  if (!(await registry.ready())) return registry.getState().listError ?? failed;
  const threadRef = threadRefOf(threadId);
  const terminal = await registry.launch(cwd, "drawer", ({ terminalId }) => {
    // The drawer opens with the terminal already placed (v1: opening it empty would claim the default terminal id).
    useTerminalUiStateStore.getState().newTerminal(threadRef, terminalId);
    focusTerminal(threadRef, terminalId);
  }, SCRIPT_TERMINAL_GRID, { queue: true });
  if (!terminal) return registry.getState().errors.drawer ?? failed;
  try {
    await client.writeTerminal(terminal.terminalId, projectScriptTerminalInput(script.command));
  } catch (failure) {
    const error = failure instanceof Error ? failure.message : failed;
    registry.reportError("drawer", error);
    return error;
  }
  return null;
}

/** The keybindings v1 reads script shortcuts from (ChatView.tsx:1662-1664 scriptKeybindings): GOAT 2 has no keybindings
 * config yet, so v1's defaults (no script bindings) until one lands. */
export const scriptKeybindings: ResolvedKeybindingsConfig = DEFAULT_RESOLVED_KEYBINDINGS;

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
