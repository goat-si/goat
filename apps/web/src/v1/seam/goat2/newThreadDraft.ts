// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's draft as v1's draft hero sees it.
// v1 targets a composer draft session at a project (composerDraftStore, useHandleNewThread); GOAT 2's new thread has one
// draft, and its target project becomes start_thread's cwd (the wire has no project field: a project is its folder).
// "No project" is v1's scratch project (useScratchProject): GOAT 2's is the host's default folder, so a thread started
// without a project sends no cwd. The host's projects (subscribe_projects) are published here by thread mode, so v1's
// useProjects (seam state/entities) lists them with the scratch project.
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { OrchestrationProjectShell, type ModelSelection, type ProjectId, type ScopedProjectRef, type ThreadId } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { useSyncExternalStore } from "react";
import type { Project as WireProject, WorkspaceStrategy } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { environmentProjectsOf } from "./sidebar/sidebarProjects";
import { resolveNewDraftStartFromOrigin } from "../../lib/chatThreadActions";
import { useRightPanelStore } from "../../rightPanelStore";

export const GOAT2_NEW_THREAD_DRAFT_ID = "goat2-new-thread";
/** The no-project folder: the host's default working folder (start_thread without cwd). */
export const GOAT2_SCRATCH_ROOT = "~";
export const GOAT2_SCRATCH_PROJECT_ID = "goat2-no-project" as ProjectId;

const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const EPOCH = "1970-01-01T00:00:00.000Z";
export const GOAT2_SCRATCH_PROJECT: EnvironmentProject = {
  ...decodeProject({ id: GOAT2_SCRATCH_PROJECT_ID, title: "No project", workspaceRoot: GOAT2_SCRATCH_ROOT, defaultModelSelection: null, scripts: [], createdAt: EPOCH, updatedAt: EPOCH }),
  environmentId: GOAT2_ENVIRONMENT_ID,
};

interface NewThreadDraftState {
  /** The chosen project; null = not chosen yet (the newest project, else no project). */
  readonly projectId: ProjectId | null;
  /** v1's logical project key for the chosen project (draft session). */
  readonly logicalProjectKey: string | null;
  readonly hostProjects: ReadonlyArray<WireProject>;
  /** The host's refusal of subscribe_projects while its projects module is a lane (P5-P); null once projects are served. */
  readonly projectsUnavailable: string | null;
  /** The new thread's workspace as v1's draft session holds it (composerDraftStore.ts:384-397): the BranchToolbar writes
   * it through setDraftThreadContext. GOAT 2 has one machine and no SSH destinations. */
  readonly workspace: NewThreadWorkspace;
}
export interface NewThreadWorkspace {
  readonly envMode: "local" | "worktree";
  readonly branch: string | null;
  readonly worktreePath: string | null;
  readonly startFromOrigin: boolean;
}
const LOCAL_WORKSPACE: NewThreadWorkspace = { envMode: "local", branch: null, worktreePath: null, startFromOrigin: false };
let state: NewThreadDraftState = { projectId: null, logicalProjectKey: null, hostProjects: [], projectsUnavailable: null, workspace: LOCAL_WORKSPACE };
const listeners = new Set<() => void>();
function set(next: NewThreadDraftState) { state = next; for (const l of listeners) l(); }
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
export const readNewThreadDraft = () => state;
export function useNewThreadDraft(): NewThreadDraftState { return useSyncExternalStore(subscribe, readNewThreadDraft, readNewThreadDraft); }

let listed: { from: ReadonlyArray<WireProject>; projects: ReadonlyArray<EnvironmentProject> } | null = null;
/** v1's project list for GOAT 2: the host's projects, then the no-project folder. */
export function listedProjects(): ReadonlyArray<EnvironmentProject> {
  if (listed?.from !== state.hostProjects) listed = { from: state.hostProjects, projects: [...environmentProjectsOf(state.hostProjects), GOAT2_SCRATCH_PROJECT] };
  return listed.projects;
}
export function useListedProjects(): ReadonlyArray<EnvironmentProject> {
  useSyncExternalStore(subscribe, readNewThreadDraft, readNewThreadDraft);
  return listedProjects();
}
export function setGoat2HostProjects(projects: ReadonlyArray<WireProject>, unavailable: string | null = null) {
  if (projects === state.hostProjects && unavailable === state.projectsUnavailable) return;
  const before = newThreadProject(state).id;
  set({ ...state, hostProjects: projects, projectsUnavailable: unavailable });
  // A newer project can become the default target (listedProjects reads the state just set): its workspace starts
  // fresh, as on any project change.
  if (newThreadProject(state).id !== before && state.workspace !== LOCAL_WORKSPACE) set({ ...state, workspace: LOCAL_WORKSPACE });
}

/** Targets the new thread at a project (v1 useNewThreadHandler / setLogicalProjectDraftThreadId). */
export function targetNewThread(projectRef: ScopedProjectRef, logicalProjectKey: string | null = null) {
  // v1 opens the target project's own draft (DraftHeroHeadline.tsx:189-201), whose workspace starts from the project's
  // defaults: GOAT 2's one draft starts its workspace fresh whenever the effective project changes.
  const before = newThreadProject(state).id;
  const next = { ...state, projectId: projectRef.projectId, logicalProjectKey };
  set(newThreadProject(next).id === before ? next : { ...next, workspace: LOCAL_WORKSPACE });
}
/** The host's newWorktreesStartFromOrigin setting (HostSettings, lane C b48ce06; v1 default on, settings.ts:1307), kept
 * current by NewThreadCanvas through HostClient.watchSettings. A host that has not answered, refuses the feed or predates
 * the field leaves it at v1's default, true. */
let newWorktreesStartFromOrigin = true;
export function setNewWorktreesStartFromOrigin(value: boolean | undefined): void {
  newWorktreesStartFromOrigin = value ?? true;
}
/** v1's env mode change for a draft (useComposerSelection.ts:251-263): New worktree takes startFromOrigin from the
 * newWorktreesStartFromOrigin setting and drops a worktree path. */
export function chooseNewThreadEnvMode(envMode: "local" | "worktree") {
  setNewThreadWorkspace({
    envMode,
    startFromOrigin: resolveNewDraftStartFromOrigin({ envMode, newWorktreesStartFromOrigin }),
    ...(envMode === "worktree" ? { worktreePath: null } : {}),
  });
}
/** v1 drops the draft after a send: the next new thread starts on the project checkout again, and its details card
 * opens again (v1 keys the card's visibility by draft, rightPanelStore.ts:1147 removeThread; GOAT 2 has one draft key). */
export function resetNewThreadWorkspace() {
  useRightPanelStore.getState().removeThread({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId });
  if (state.workspace !== LOCAL_WORKSPACE) set({ ...state, workspace: LOCAL_WORKSPACE });
}
/** v1 setDraftThreadContext for the new thread's workspace (only the keys given change). */
export function setNewThreadWorkspace(patch: Partial<NewThreadWorkspace>) {
  const workspace: { -readonly [K in keyof NewThreadWorkspace]: NewThreadWorkspace[K] } = { ...state.workspace };
  if (patch.envMode !== undefined) workspace.envMode = patch.envMode;
  if (patch.branch !== undefined) workspace.branch = patch.branch;
  if (patch.worktreePath !== undefined) workspace.worktreePath = patch.worktreePath;
  if (patch.startFromOrigin !== undefined) workspace.startFromOrigin = patch.startFromOrigin;
  set({ ...state, workspace });
}

/** The project the new thread starts in: the chosen one, else the newest host project, else no project. GOAT 2
 * difference: v1 defaults to the last-used project (localStorage goat:last-used-project:v1), else the first in list
 * order (useHandleNewThread.ts:538-567); GOAT 2 keeps the choice for the app session and defaults to the newest. */
export function newThreadProject(s: NewThreadDraftState = state): EnvironmentProject {
  const projects = listedProjects();
  const chosen = s.projectId === null ? null : projects.find((p) => p.id === s.projectId);
  if (chosen) return chosen;
  const newest = projects.filter((p) => p.id !== GOAT2_SCRATCH_PROJECT_ID).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0];
  return newest ?? GOAT2_SCRATCH_PROJECT;
}
/** start_thread's cwd for the new thread: the project's folder, none without a project. */
export function newThreadCwd(s: NewThreadDraftState = state): string | undefined {
  const project = newThreadProject(s);
  return project.id === GOAT2_SCRATCH_PROJECT_ID ? undefined : project.workspaceRoot;
}
/** The draft session v1 reads (composerDraftStore getDraftSession). */
// One object per draft state and project list: the draft store is a zustand store (P3-D), and a selector returning a
// fresh object on every read would loop useSyncExternalStore.
let sessionCache: { readonly from: NewThreadDraftState; readonly projects: ReadonlyArray<EnvironmentProject>; readonly session: ReturnType<typeof buildSession> } | null = null;
export function newThreadDraftSession() {
  const projects = listedProjects();
  if (sessionCache?.from !== state || sessionCache.projects !== projects) sessionCache = { from: state, projects, session: buildSession() };
  return sessionCache.session;
}
function buildSession() {
  const project = newThreadProject();
  // No thread exists yet: the draft's own id stands in for v1's draft thread id (toast.tsx routes a draft by it).
  return { environmentId: GOAT2_ENVIRONMENT_ID, threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId, projectId: project.id, logicalProjectKey: state.logicalProjectKey ?? project.id, promotedTo: null, ...state.workspace, sshDestination: null };
}
/** The new thread's project default model (v1 applies a project's default to a fresh draft, useHandleNewThread.ts:507-513). */
export function newThreadDefaultModel(s: NewThreadDraftState = state): ModelSelection | null {
  return newThreadProject(s).defaultModelSelection ?? null;
}
/** start_thread's workspaceStrategy for the draft's BranchToolbar choice: the host default (nothing) for the project
 * checkout on its current ref; root on a chosen ref; a new worktree from the chosen ref, else from HEAD. No project, no
 * strategy (the no-project folder is not a repository). */
export function newThreadWorkspaceStrategy(s: NewThreadDraftState = state): WorkspaceStrategy | undefined {
  if (newThreadProject(s).id === GOAT2_SCRATCH_PROJECT_ID) return undefined;
  const { envMode, branch, worktreePath, startFromOrigin } = s.workspace;
  // A branch already checked out in a worktree keeps that worktree (v1 resolveDraftEnvModeAfterBranchChange).
  if (worktreePath !== null) return { type: "existing_worktree", worktreePath, ...(branch !== null ? { branch } : {}) };
  // GOAT 2 difference: v1 seeds the base from the checkout's current branch (git status) and refuses a send without one
  // (composerTurnPlan.ts:40-43); GOAT 2 has no git status yet, so the base is HEAD (v1's server default too,
  // ChannelDispatcher.ts:366) until a ref is chosen.
  if (envMode === "worktree") return { type: "worktree", baseRef: branch ?? "HEAD", startFromOrigin };
  return branch === null ? undefined : { type: "root", branch };
}
