// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's draft as v1's draft hero sees it.
// v1 targets a composer draft session at a project (composerDraftStore, useHandleNewThread); GOAT 2's new thread has one
// draft, and its target project becomes start_thread's cwd (the wire has no project field: a project is its folder).
// "No project" is v1's scratch project (useScratchProject): GOAT 2's is the host's default folder, so a thread started
// without a project sends no cwd. The host's projects (subscribe_projects) are published here by thread mode, so v1's
// useProjects (seam state/entities) lists them with the scratch project.
import { executionMachineBlocksStart, type ResolvedExecutionMachine } from "@goat2/client";
import { withoutPersistence } from "@goat2/client/persistence";
import type { EnvironmentProject } from "@goat2/client-runtime/state/models";
import { EnvironmentId, OrchestrationProjectShell, repositoryGroupingKeyOf, type ModelSelection, type ProjectId, type RepositoryIdentity, type ScopedProjectRef, type ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { useEffect, useSyncExternalStore } from "react";
import type { MachineRef, Project as WireProject, ServerProviderEntry, WorkspaceStrategy } from "@goat2/contracts-rs";
import { isAbsolutePath } from "@goat2/shared/path";
import { readFolderWorkspace, workspaceFolderKey, type FolderWorkspace } from "./folderWorkspaces";
import { isHostedWeb } from "./hosted/hostedHttp";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { resolveNewDraftStartFromOrigin } from "./lib/chatThreadActions";
import { useRightPanelStore } from "./rightPanelStore";
import { normalizeWireProject } from "./wireProject";
import { readSavedWorkspace, saveWorkspace } from "./newThreadWorkspaceStorage";
import { folderNameOf } from "./remoteProject";
import { isAuxiliaryCheckoutRoot, readGroupTarget, recordGroupTarget, type GroupTargetMemoryEntry } from "./sidebar/groupTargetMemory.ts";
import { trimFolder } from "@goat2/contracts-rs";
import { NO_ACCOUNT_VIEW, startsUnasked, type AccountView } from "./providers/accounts.ts";
// #6109: a new thread can also join a top section (its + opened this draft); that pick lives beside the draft, which
// the entry holds, so the thread view reading it adds no chunk.
export { joinStartedThread, pendingTopSectionForStart } from "./sidebar/newThreadSection.ts";

export const GOAT2_NEW_THREAD_DRAFT_ID = "goat2-new-thread";
/** Last-used project key persisted across reloads (matches GOAT 1 useHandleNewThread.ts:65). */
export const LAST_USED_PROJECT_STORAGE_KEY = "goat:last-used-project:v1";
/** Last-used model & effort selection persisted for New Chat pre-selection (NEW-CHAT-MODEL-01). */
export const LAST_USED_MODEL_STORAGE_KEY = "goat:last-used-model:v1";
/** The no-project folder: the host's default working folder (start_thread without cwd). */
export const GOAT2_SCRATCH_ROOT = "~";
export const GOAT2_SCRATCH_PROJECT_ID = "goat2-no-project" as ProjectId;

export interface PersistedModelSelection {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: Array<{ id: string; value: string | boolean }> | null;
}

function normalizePersistedModelSelection(raw: unknown): PersistedModelSelection | null {
  if (!raw || typeof raw !== "object") return null;
  const candidate = raw as { instanceId?: unknown; model?: unknown; options?: unknown };
  if (typeof candidate.instanceId !== "string" || candidate.instanceId.trim().length === 0) return null;
  if (typeof candidate.model !== "string" || candidate.model.trim().length === 0) return null;
  let options: Array<{ id: string; value: string | boolean }> | undefined;
  if (Array.isArray(candidate.options)) {
    const clean = candidate.options.filter(
      (o): o is { id: string; value: string | boolean } =>
        Boolean(o) &&
        typeof o === "object" &&
        typeof (o as { id?: unknown }).id === "string" &&
        (typeof (o as { value?: unknown }).value === "string" || typeof (o as { value?: unknown }).value === "boolean"),
    );
    if (clean.length > 0) options = clean.map((o) => ({ id: o.id, value: o.value }));
  }
  return options ? withoutPersistence({ instanceId: candidate.instanceId, model: candidate.model, options }) : { instanceId: candidate.instanceId, model: candidate.model };
}

let cachedLastUsedModel: PersistedModelSelection | null | undefined;
const lastUsedModelListeners = new Set<() => void>();

export function readPersistedLastUsedModel(): PersistedModelSelection | null {
  if (cachedLastUsedModel !== undefined) return cachedLastUsedModel;
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(LAST_USED_MODEL_STORAGE_KEY);
    if (!raw) {
      cachedLastUsedModel = null;
      return null;
    }
    cachedLastUsedModel = normalizePersistedModelSelection(JSON.parse(raw));
    return cachedLastUsedModel;
  } catch {
    cachedLastUsedModel = null;
    return null;
  }
}

export function writePersistedLastUsedModel(selection: PersistedModelSelection | null): void {
  const normalized = selection ? normalizePersistedModelSelection(selection) : null;
  cachedLastUsedModel = normalized;
  if (typeof window !== "undefined") {
    try {
      if (normalized) {
        window.localStorage.setItem(LAST_USED_MODEL_STORAGE_KEY, JSON.stringify(normalized));
      } else {
        window.localStorage.removeItem(LAST_USED_MODEL_STORAGE_KEY);
      }
    } catch {
      // Storage unavailable (private mode / quota); keep in-memory cache.
    }
  }
  for (const listener of lastUsedModelListeners) listener();
}

function subscribeLastUsedModel(listener: () => void): () => void {
  lastUsedModelListeners.add(listener);
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === LAST_USED_MODEL_STORAGE_KEY) {
      cachedLastUsedModel = undefined;
      listener();
    }
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    lastUsedModelListeners.delete(listener);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

export function useLastUsedModelSelection(): PersistedModelSelection | null {
  return useSyncExternalStore(subscribeLastUsedModel, readPersistedLastUsedModel, () => null);
}

/** Safe fallback for NEW-CHAT-MODEL-01: the first model of the first healthy provider account a chat may start on without a
 * person picking it. None is left when every one is limited, spends credits or bills per use next to a plan. */
export function firstHealthyProviderSelection(
  entries: ReadonlyArray<ServerProviderEntry> | null | undefined,
  view: AccountView = NO_ACCOUNT_VIEW,
): PersistedModelSelection | null {
  if (!entries || entries.length === 0) return null;
  const usable = entries.filter((e) => e.probe.models[0] !== undefined && startsUnasked(entries, e, e.probe.models[0].slug, view));
  const enabled = usable.find((e) => e.probe.status === "ready") ?? usable[0];
  const firstModel = enabled?.probe.models[0];
  if (!enabled || !firstModel) return null;
  return { instanceId: enabled.instanceId, model: firstModel.slug };
}

const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const decodeProjectOption = Schema.decodeUnknownOption(Schema.toCodecJson(OrchestrationProjectShell));

/** Decodes active host projects into v1 EnvironmentProjects without importing sidebarProjects (avoids circular hook deps). */
function decodeHostProjects(
  projects: ReadonlyArray<WireProject>,
  environmentId: EnvironmentId = GOAT2_ENVIRONMENT_ID,
): ReadonlyArray<EnvironmentProject> {
  const out: EnvironmentProject[] = [];
  for (const project of projects) {
    if (project.archivedAt || project.deletedAt) continue;
    const decoded = decodeProjectOption(normalizeWireProject(project));
    if (Option.isNone(decoded)) continue;
    out.push({ ...decoded.value, environmentId });
  }
  return out;
}
const EPOCH = "1970-01-01T00:00:00.000Z";
export const GOAT2_SCRATCH_PROJECT: EnvironmentProject = {
  ...decodeProject({ id: GOAT2_SCRATCH_PROJECT_ID, title: "No project", workspaceRoot: GOAT2_SCRATCH_ROOT, defaultModelSelection: null, scripts: [], createdAt: EPOCH, updatedAt: EPOCH }),
  environmentId: GOAT2_ENVIRONMENT_ID,
};

export type NewThreadIntent = { intent: "default" } | { intent: "explicit"; machine: MachineRef | null };
const initialRouting = { intent: "default", generation: 0, blocked: { kind: "pending", source: null } } as const;

interface NewThreadDraftState {
  readonly intent: NewThreadIntent["intent"];
  readonly generation: number;
  readonly blocked: ResolvedExecutionMachine | null;
  readonly machine: MachineRef | null;
  readonly machineRevision: number;
  readonly additionalWorkspaceRoots: readonly string[];
  readonly namedWorkspace: FolderWorkspace | null;
  /** The chosen project; null = not chosen yet (the newest project, else no project). */
  readonly projectId: ProjectId | null;
  /** v1's logical project key for the chosen project (draft session). */
  readonly logicalProjectKey: string | null;
  readonly hostProjects: ReadonlyArray<WireProject>;
  readonly remoteProviders: ServerProviderEntry[] | null;
  readonly worktreeProjectIds: readonly string[];
  /** The other machine takes Add project from here (lane RP); null until its options answered. */
  readonly remoteAddProject: boolean | null;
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
/** The host's newWorktreesStartFromOrigin setting (HostSettings, lane C b48ce06; v1 default on, settings.ts:1307), kept
 * current by NewThreadCanvas through HostClient.watchSettings. A host that has not answered, refuses the feed or predates
 * the field leaves it at v1's default, true. */
let newWorktreesStartFromOrigin = true;
/** Tracks whether the person explicitly changed the draft's workspace controls since the last project switch/reset. */
let workspaceExplicit = false;

function sameWorkspace(left: NewThreadWorkspace, right: NewThreadWorkspace): boolean {
  return (
    left.envMode === right.envMode &&
    left.branch === right.branch &&
    left.worktreePath === right.worktreePath &&
    left.startFromOrigin === right.startFromOrigin
  );
}

function defaultWorkspaceForProject(project: EnvironmentProject): NewThreadWorkspace {
  if (project.id === GOAT2_SCRATCH_PROJECT_ID) return LOCAL_WORKSPACE;
  if (project.defaultThreadEnvMode === "worktree") {
    return {
      envMode: "worktree",
      branch: null,
      worktreePath: null,
      startFromOrigin: resolveNewDraftStartFromOrigin({ envMode: "worktree", newWorktreesStartFromOrigin }),
    };
  }
  return LOCAL_WORKSPACE;
}

function readPersistedLastUsedProjectId(): string | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(LAST_USED_PROJECT_STORAGE_KEY);
    if (!raw) return null;
    try {
      const parsed: unknown = JSON.parse(raw);
      return typeof parsed === "string" && parsed.trim().length > 0 ? parsed : null;
    } catch {
      return raw.trim().length > 0 ? raw : null;
    }
  } catch {
    return null;
  }
}

function writePersistedLastUsedProjectId(projectId: ProjectId): void {
  if (typeof window === "undefined" || projectId === GOAT2_SCRATCH_PROJECT_ID) return;
  try {
    window.localStorage.setItem(LAST_USED_PROJECT_STORAGE_KEY, JSON.stringify(projectId));
  } catch {
    // Storage may be unavailable or full; keep session selection in memory.
  }
}

let localProjects: ReadonlyArray<WireProject> = [];
let localUnavailable: string | null = null;
let localDraftTarget: { projectId: ProjectId | null; logicalProjectKey: string | null } | null = null;
/** Pinned project just added on a remote machine while its options load (prevents flicker to No project). */
let pinnedRemoteProject: { readonly nodeId: string; readonly project: WireProject } | null = null;
let state: NewThreadDraftState = { ...initialRouting, machine: null, machineRevision: 0, namedWorkspace: null, additionalWorkspaceRoots: [], projectId: null, logicalProjectKey: null, hostProjects: [], remoteProviders: null, worktreeProjectIds: [], remoteAddProject: null, projectsUnavailable: null, workspace: LOCAL_WORKSPACE };
let pendingLocalWorkspace = readSavedWorkspace();

function persistLocalWorkspace() {
  pendingLocalWorkspace = null;
  if (state.machine || (!state.namedWorkspace && !workspaceExplicit && state.additionalWorkspaceRoots.length === 0)) {
    saveWorkspace(null);
    return;
  }
  const project = newThreadProject(state);
  saveWorkspace({ ...(state.namedWorkspace ? { namedWorkspace: state.namedWorkspace } : {}),
    projectId: project.id, projectRoot: project.workspaceRoot, workspace: state.workspace,
    roots: state.additionalWorkspaceRoots, explicit: workspaceExplicit });
}
const listeners = new Set<() => void>();
function set(next: NewThreadDraftState) {
  // A local grant and selected checkout expire when the person switches machines.
  if (state.machineRevision !== next.machineRevision) {
    pendingLocalWorkspace = null;
    saveWorkspace(null);
  }
  // Paths belong to the machine that resolved them. A machine switch starts a new selection.
  state = state.machineRevision === next.machineRevision ? next : { ...next, namedWorkspace: null, additionalWorkspaceRoots: [] };
  for (const l of listeners) l();
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
export const subscribeNewThreadDraft = subscribe;
export const readNewThreadDraft = () => state;
export const readLocalHostProjects = () => ({ projects: localProjects, unavailable: localUnavailable });
export function useNewThreadDraft(): NewThreadDraftState { return useSyncExternalStore(subscribe, readNewThreadDraft, readNewThreadDraft); }

export function __resetNewThreadDraftForTests(): void {
  newWorktreesStartFromOrigin = true;
  workspaceExplicit = false;
  cachedLastUsedModel = undefined;
  listed = null;
  draftListed = null;
  sessionCache = null;
  pendingLocalWorkspace = null;
  localProjects = []; localUnavailable = null; localDraftTarget = null;
  carriedProject = null;
  pinnedRemoteProject = null;
  set({ ...initialRouting, machine: null, machineRevision: 0, namedWorkspace: null, additionalWorkspaceRoots: [], projectId: null, logicalProjectKey: null, hostProjects: [], remoteProviders: null, worktreeProjectIds: [], remoteAddProject: null, projectsUnavailable: null, workspace: LOCAL_WORKSPACE });
}

type Routing = Pick<NewThreadDraftState, "intent" | "generation" | "blocked">;

/** Choose the intent before navigation. A late settings or fleet reply cannot change a new draft. */
export function beginNewThreadDraft(choice: NewThreadIntent, project?: WireProject | null) {
  if (choice.intent === "explicit" && choice.machine && project) {
    targetNewThreadOnMachine(choice.machine, project);
    return;
  }
  switchMachine(choice.intent === "explicit" ? choice.machine : null, {
    intent: choice.intent, generation: state.generation + 1,
    blocked: choice.intent === "explicit" ? null : initialRouting.blocked,
  });
}

export function applyNewThreadDefault(generation: number, resolved: ResolvedExecutionMachine) {
  if (state.intent !== "default" || state.generation !== generation) return;
  const machine = resolved.kind === "remote" ? { nodeId: resolved.nodeId, name: resolved.name } : null;
  const blocked = executionMachineBlocksStart(resolved) ? resolved : null;
  if (machine?.nodeId === state.machine?.nodeId && machine?.name === state.machine?.name &&
      JSON.stringify(blocked) === JSON.stringify(state.blocked)) return;
  switchMachine(machine, { intent: "default", generation, blocked });
}

export function targetNewThreadMachine(machine: MachineRef | null) {
  switchMachine(machine, { intent: "explicit", generation: state.generation, blocked: null });
}

export interface RemoteGroupTargetOptions {
  readonly logicalProjectKey: string | null;
  readonly repositoryKey?: string | null;
  readonly folder?: string | null;
  readonly preferredProjectId?: string | null;
  readonly preferredWorkspaceRoot?: string | null;
}

/**
 * Atomically targets New Chat at a remote machine for a clicked repository/folder group.
 * Arms `carriedProject` strictly from the clicked group (never the previous unrelated draft project)
 * and preserves `logicalProjectKey` so remote checkout selection updates group target memory.
 */
export function targetNewThreadRemoteGroup(machine: MachineRef, options: RemoteGroupTargetOptions) {
  pinnedRemoteProject = null;
  workspaceExplicit = false;
  if (!state.machine) localDraftTarget = { projectId: state.projectId, logicalProjectKey: state.logicalProjectKey };
  const sameMachine = state.machine?.nodeId === machine.nodeId;
  const groupCarry: CarriedProject = {
    repositoryKey: options.repositoryKey?.trim() || null,
    folder: options.folder?.trim() || "",
    preferredProjectId: options.preferredProjectId?.trim() || null,
    preferredWorkspaceRoot: options.preferredWorkspaceRoot?.trim() || null,
    logicalProjectKey: options.logicalProjectKey,
    envMode: "local",
    startFromOrigin: false,
    explicit: false,
  };
  if (sameMachine && state.remoteProviders !== null) {
    carriedProject = null;
    const matched = matchCarriedProject(groupCarry, state.hostProjects);
    const next: NewThreadDraftState = {
      ...state,
      intent: "explicit",
      generation: state.generation + 1,
      blocked: null,
      machine,
      projectId: matched ? (matched.id as ProjectId) : GOAT2_SCRATCH_PROJECT_ID,
      logicalProjectKey: options.logicalProjectKey,
      workspace: LOCAL_WORKSPACE,
    };
    if (matched && options.logicalProjectKey) {
      recordGroupTarget(options.logicalProjectKey, {
        machineNodeId: machine.nodeId,
        machineName: machine.name,
        projectId: matched.id,
        workspaceRoot: matched.workspaceRoot,
      });
    }
    set({
      ...next,
      workspace: matched && state.worktreeProjectIds.includes(matched.id)
        ? defaultWorkspaceForProject(newThreadProject(next))
        : LOCAL_WORKSPACE,
    });
    return;
  }
  carriedProject = groupCarry;
  set({
    ...state,
    intent: "explicit",
    generation: state.generation + 1,
    blocked: null,
    machine,
    machineRevision: sameMachine ? state.machineRevision : state.machineRevision + 1,
    hostProjects: sameMachine ? state.hostProjects : [],
    remoteProviders: null,
    worktreeProjectIds: [],
    remoteAddProject: null,
    projectsUnavailable: null,
    projectId: GOAT2_SCRATCH_PROJECT_ID,
    logicalProjectKey: options.logicalProjectKey,
    workspace: LOCAL_WORKSPACE,
  });
}

function normalizedGroupRepoKey(groupKey: string | null | undefined): string | null {
  if (!groupKey) return null;
  const trimmed = groupKey.trim();
  if (!trimmed) return null;
  const stripped = trimmed.startsWith("folder:repo:")
    ? trimmed.slice("folder:repo:".length)
    : trimmed.startsWith("repo:")
      ? trimmed.slice("repo:".length)
      : trimmed;
  return stripped.split("::")[0]?.trim() || null;
}

function projectBelongsToGroupKey(
  project: Pick<EnvironmentProject, "id" | "repositoryIdentity">,
  groupKey: string | null,
): boolean {
  if (!groupKey || project.id === GOAT2_SCRATCH_PROJECT_ID) return false;
  const repoKey = repositoryKeyOf(project.repositoryIdentity);
  const groupRepo = normalizedGroupRepoKey(groupKey);
  return repoKey !== null && groupRepo !== null && repoKey === groupRepo;
}

function switchMachine(machine: MachineRef | null, routing: Routing) {
  if (state.machine?.nodeId === machine?.nodeId) {
    set({ ...state, ...routing, machine });
    return;
  }
  pinnedRemoteProject = null;
  const activeGroupKey = state.logicalProjectKey;
  const remembered = activeGroupKey ? readGroupTarget(activeGroupKey) : null;
  const targetNodeId = machine?.nodeId ?? null;
  const matchingRemembered =
    remembered && remembered.machineNodeId === targetNodeId ? remembered : null;
  // A carry still waiting for the previous machine's answer goes on to the next machine (the person switched again
  // before it answered); a project chosen by hand, or an answer without the project, has cleared it already.
  const pending = state.machine !== null && state.remoteProviders === null ? carriedProject : null;
  const baseCarry = carryOf(newThreadProject(state), activeGroupKey, matchingRemembered) ?? pending;
  carriedProject = baseCarry
    ? {
        ...baseCarry,
        preferredProjectId: matchingRemembered?.projectId ?? baseCarry.preferredProjectId ?? null,
        preferredWorkspaceRoot: matchingRemembered?.workspaceRoot ?? baseCarry.preferredWorkspaceRoot ?? null,
        logicalProjectKey: activeGroupKey ?? baseCarry.logicalProjectKey ?? null,
      }
    : activeGroupKey && normalizedGroupRepoKey(activeGroupKey)
      ? {
          repositoryKey: normalizedGroupRepoKey(activeGroupKey),
          folder: "",
          preferredProjectId: matchingRemembered?.projectId ?? null,
          preferredWorkspaceRoot: matchingRemembered?.workspaceRoot ?? null,
          logicalProjectKey: activeGroupKey,
          envMode: "local",
          startFromOrigin: false,
          explicit: false,
        }
      : null;
  workspaceExplicit = false;
  if (!state.machine && machine) localDraftTarget = { projectId: state.projectId, logicalProjectKey: state.logicalProjectKey };
  // Back on this machine, the same project here wins over the one chosen before leaving (GOAT 1 keeps the logical project).
  const localMatch = machine ? null : matchCarriedProject(carriedProject, localProjects);
  const nextLogicalProjectKey = machine
    ? activeGroupKey
    : localMatch
      ? (activeGroupKey ?? localDraftTarget?.logicalProjectKey ?? null)
      : (localDraftTarget?.logicalProjectKey ?? null);
  const next = {
    ...state,
    ...routing,
    machine,
    machineRevision: state.machineRevision + 1,
    hostProjects: machine ? [] : localProjects,
    remoteProviders: null,
    worktreeProjectIds: [],
    remoteAddProject: null,
    projectsUnavailable: machine ? null : localUnavailable,
    projectId: machine ? GOAT2_SCRATCH_PROJECT_ID : (localMatch?.id as ProjectId | undefined) ?? localDraftTarget?.projectId ?? null,
    logicalProjectKey: nextLogicalProjectKey,
    workspace: LOCAL_WORKSPACE,
  };
  if (machine) { set(next); return; }
  const after = newThreadProject(next);
  if (routing.intent === "explicit" && nextLogicalProjectKey) {
    recordGroupTarget(nextLogicalProjectKey, {
      machineNodeId: null,
      machineName: null,
      projectId: after.id === GOAT2_SCRATCH_PROJECT_ID ? null : String(after.id),
      workspaceRoot: after.id === GOAT2_SCRATCH_PROJECT_ID ? null : after.workspaceRoot,
    });
  }
  set({ ...next, workspace: localMatch ? carriedWorkspace(carriedProject, after, true) : defaultWorkspaceForProject(after) });
  carriedProject = null;
  localDraftTarget = null;
}

export function setRemoteNewThreadOptions(machine: MachineRef, projects: WireProject[], providers: ServerProviderEntry[], worktreeProjectIds: string[], addProject = false) {
  if (state.machine?.nodeId !== machine.nodeId) return;
  const remoteAddProject = addProject;
  const pinned = pinnedRemoteProject?.nodeId === machine.nodeId ? pinnedRemoteProject.project : null;
  pinnedRemoteProject = null;
  const mergedProjects = pinned && !projects.some((p) => p.id === pinned.id) ? [...projects, pinned] : projects;
  // The project the draft had before the switch, if this machine has it and no project was chosen here since.
  const carry = carriedProject;
  const nextLogicalProjectKey = carry?.logicalProjectKey ?? state.logicalProjectKey;
  const match = state.projectId === GOAT2_SCRATCH_PROJECT_ID ? matchCarriedProject(carry, mergedProjects) : null;
  carriedProject = null;
  if (match) {
    const next = {
      ...state,
      hostProjects: mergedProjects,
      remoteProviders: providers,
      worktreeProjectIds,
      remoteAddProject,
      projectsUnavailable: null,
      projectId: match.id as ProjectId,
      logicalProjectKey: nextLogicalProjectKey,
    };
    if (state.intent === "explicit" && nextLogicalProjectKey) {
      recordGroupTarget(nextLogicalProjectKey, {
        machineNodeId: machine.nodeId,
        machineName: machine.name,
        projectId: match.id,
        workspaceRoot: match.workspaceRoot,
      });
    }
    set({ ...next, workspace: carriedWorkspace(carry, newThreadProject(next), worktreeProjectIds.includes(match.id)) });
    return;
  }
  const workspace = state.projectId && worktreeProjectIds.includes(state.projectId) ? state.workspace : LOCAL_WORKSPACE;
  set({ ...state, hostProjects: mergedProjects, remoteProviders: providers, worktreeProjectIds, remoteAddProject, projectsUnavailable: null, workspace });
}

/** Atomically targets New Chat at a remote machine and one of its projects (e.g. after adding a project on another
 * machine from Sidebar +, Command Palette, or another screen). */
export function targetNewThreadOnMachine(machine: MachineRef, project: WireProject) {
  carriedProject = null;
  workspaceExplicit = false;
  if (!state.machine) localDraftTarget = { projectId: state.projectId, logicalProjectKey: state.logicalProjectKey };
  const sameMachine = state.machine?.nodeId === machine.nodeId;
  pinnedRemoteProject = { nodeId: machine.nodeId, project };
  const hostProjects = sameMachine
    ? [...state.hostProjects.filter((p) => p.id !== project.id), project]
    : [project];
  const keptLogicalKey =
    state.logicalProjectKey &&
    projectBelongsToGroupKey(
      { id: project.id as ProjectId, repositoryIdentity: (project.repositoryIdentity as RepositoryIdentity | null | undefined) ?? null },
      state.logicalProjectKey,
    )
      ? state.logicalProjectKey
      : null;
  const next: NewThreadDraftState = {
    ...state,
    intent: "explicit", generation: state.generation + 1, blocked: null,
    machine,
    machineRevision: sameMachine ? state.machineRevision : state.machineRevision + 1,
    projectId: project.id as ProjectId,
    logicalProjectKey: keptLogicalKey,
    hostProjects,
    remoteProviders: sameMachine ? state.remoteProviders : null,
    worktreeProjectIds: sameMachine ? state.worktreeProjectIds : [],
    remoteAddProject: sameMachine ? state.remoteAddProject : true,
    projectsUnavailable: null,
    workspace: LOCAL_WORKSPACE,
  };
  if (keptLogicalKey) {
    recordGroupTarget(keptLogicalKey, {
      machineNodeId: machine.nodeId,
      machineName: machine.name,
      projectId: project.id,
      workspaceRoot: project.workspaceRoot,
    });
  }
  set({
    ...next,
    workspace: sameMachine && state.worktreeProjectIds.includes(project.id)
      ? defaultWorkspaceForProject(newThreadProject(next))
      : LOCAL_WORKSPACE,
  });
}

/** Lane RP: a project just added on the draft's other machine joins its list, so the draft can target it at once (the
 * machine's options are asked again on the next machine switch). */
export function addRemoteNewThreadProject(machine: MachineRef, project: WireProject) {
  if (state.machine?.nodeId !== machine.nodeId) return;
  const hostProjects = [...state.hostProjects.filter((p) => p.id !== project.id), project];
  set({ ...state, hostProjects });
}

/**
 * The project a machine switch carries over. GOAT 1 retargets the draft to the same logical project on the picked machine
 * (ChatView.tsx:1148-1158, useLogicalProjectEnvironments.ts:57-64 @ 916b5ccc1b2): the same repository grouping key
 * (repositoryGroupingKeyOf, v1 environment.ts:428-430); GOAT 2 also matches a project without an identity by its folder
 * name, as remote threads join projects here (remoteProject.ts). An explicit workspace choice carries too
 * (v1 retargetDraftWorkspace.ts:80-89); a new worktree's base ref does not (the refs are that machine's).
 */
interface CarriedProject {
  readonly repositoryKey: string | null;
  readonly folder: string;
  readonly preferredProjectId?: string | null;
  readonly preferredWorkspaceRoot?: string | null;
  readonly logicalProjectKey?: string | null;
  readonly envMode: NewThreadWorkspace["envMode"];
  readonly startFromOrigin: boolean;
  readonly explicit: boolean;
}
let carriedProject: CarriedProject | null = null;

function repositoryKeyOf(identity: RepositoryIdentity | WireProject["repositoryIdentity"] | null | undefined): string | null {
  return identity ? repositoryGroupingKeyOf(identity as RepositoryIdentity) : null;
}

function carryOf(
  project: EnvironmentProject,
  logicalProjectKey: string | null = null,
  remembered: GroupTargetMemoryEntry | null = null,
): CarriedProject | null {
  if (project.id === GOAT2_SCRATCH_PROJECT_ID) return null;
  return {
    repositoryKey: repositoryKeyOf(project.repositoryIdentity),
    folder: folderNameOf(project.workspaceRoot),
    preferredProjectId: remembered?.projectId ?? null,
    preferredWorkspaceRoot: remembered?.workspaceRoot ?? null,
    logicalProjectKey,
    envMode: state.workspace.envMode,
    startFromOrigin: state.workspace.startFromOrigin,
    explicit: workspaceExplicit,
  };
}

/** The one active project on the target machine that is the carried project, else null (none, or two equally good). */
export function matchCarriedProject(carry: CarriedProject | null, projects: ReadonlyArray<WireProject>): WireProject | null {
  if (!carry) return null;
  const active = projects.filter((p) => !p.archivedAt && !p.deletedAt);
  const compatibleRepo = (p: WireProject) => {
    if (carry.repositoryKey === null) return true;
    const key = repositoryKeyOf(p.repositoryIdentity);
    return key === null || key === carry.repositoryKey;
  };
  if (carry.preferredProjectId) {
    const byId = active.find((p) => p.id === carry.preferredProjectId && compatibleRepo(p));
    if (byId) return byId;
  }
  if (carry.preferredWorkspaceRoot) {
    const normWanted = trimFolder(carry.preferredWorkspaceRoot);
    const byRoot = active.find((p) => trimFolder(p.workspaceRoot) === normWanted && compatibleRepo(p));
    if (byRoot) return byRoot;
  }
  const sameFolder = (p: WireProject) => carry.folder !== "" && folderNameOf(p.workspaceRoot) === carry.folder;
  if (carry.repositoryKey !== null) {
    const byKey = active.filter((p) => repositoryKeyOf(p.repositoryIdentity) === carry.repositoryKey);
    if (byKey.length === 1) return byKey[0] ?? null;
    if (byKey.length > 1) {
      const byFolder = byKey.filter(sameFolder);
      if (byFolder.length === 1) return byFolder[0] ?? null;
      const slug = carry.repositoryKey.split("/").filter(Boolean).at(-1)?.toLowerCase() ?? "";
      const [preferred] = byKey.toSorted((a, b) => {
        const aClean = !isAuxiliaryCheckoutRoot(a.workspaceRoot);
        const bClean = !isAuxiliaryCheckoutRoot(b.workspaceRoot);
        const aSlug = slug.length > 0 && folderNameOf(a.workspaceRoot).toLowerCase() === slug;
        const bSlug = slug.length > 0 && folderNameOf(b.workspaceRoot).toLowerCase() === slug;
        return (
          Number(bClean && bSlug) - Number(aClean && aSlug) ||
          Number(bClean) - Number(aClean) ||
          Number(bSlug) - Number(aSlug) ||
          a.workspaceRoot.length - b.workspaceRoot.length ||
          a.workspaceRoot.localeCompare(b.workspaceRoot)
        );
      });
      return preferred ?? null;
    }
  }
  // No identity on one side: the folder name, among projects that do not name another repository.
  const byFolder = active.filter((p) => sameFolder(p) && (carry.repositoryKey === null || repositoryKeyOf(p.repositoryIdentity) === null));
  return byFolder.length === 1 ? (byFolder[0] ?? null) : null;
}

function carriedWorkspace(carry: CarriedProject | null, project: EnvironmentProject, offersWorktree: boolean): NewThreadWorkspace {
  if (carry?.explicit && carry.envMode === "worktree" && offersWorktree && project.id !== GOAT2_SCRATCH_PROJECT_ID) {
    workspaceExplicit = true;
    return { envMode: "worktree", branch: null, worktreePath: null, startFromOrigin: carry.startFromOrigin };
  }
  if (carry?.explicit) {
    workspaceExplicit = true;
    return LOCAL_WORKSPACE;
  }
  return offersWorktree ? defaultWorkspaceForProject(project) : LOCAL_WORKSPACE;
}

export function clearRemoteNewThreadOptions(machine: MachineRef) {
  if (state.machine?.nodeId !== machine.nodeId) return;
  const pinned = pinnedRemoteProject?.nodeId === machine.nodeId ? pinnedRemoteProject.project : null;
  set({
    ...state,
    hostProjects: pinned ? [pinned] : [],
    remoteProviders: null,
    worktreeProjectIds: [],
    remoteAddProject: null,
  });
}

let listed: { from: ReadonlyArray<WireProject>; projects: ReadonlyArray<EnvironmentProject> } | null = null;
let draftListed: { from: ReadonlyArray<WireProject>; environmentId: EnvironmentId; projects: ReadonlyArray<EnvironmentProject> } | null = null;
/** The v1 environment id for the active new-thread draft: the remote machine's nodeId when targeting another machine, else local. */
export function draftEnvironmentId(s: Pick<NewThreadDraftState, "machine"> = state): EnvironmentId {
  return s.machine ? EnvironmentId.make(s.machine.nodeId) : GOAT2_ENVIRONMENT_ID;
}
/** Resolves the MachineRef for a non-local EnvironmentId (for remote list_refs). */
export function remoteMachineForEnvironment(environmentId: EnvironmentId): MachineRef | null {
  if (environmentId === GOAT2_ENVIRONMENT_ID) return null;
  if (state.machine?.nodeId === environmentId) return state.machine;
  return { nodeId: environmentId, name: environmentId };
}
/** v1's project list for GOAT 2: the host's projects, then the no-project folder. */
export function listedProjects(): ReadonlyArray<EnvironmentProject> {
  if (listed?.from !== localProjects) listed = { from: localProjects, projects: [...decodeHostProjects(localProjects, GOAT2_ENVIRONMENT_ID), GOAT2_SCRATCH_PROJECT] };
  return listed.projects;
}
export function draftProjects(s: NewThreadDraftState = state): ReadonlyArray<EnvironmentProject> {
  const environmentId = draftEnvironmentId(s);
  if (!s.machine && s.hostProjects === localProjects) return listedProjects();
  if (draftListed?.from !== s.hostProjects || draftListed.environmentId !== environmentId) {
    const scratch = environmentId === GOAT2_ENVIRONMENT_ID ? GOAT2_SCRATCH_PROJECT : { ...GOAT2_SCRATCH_PROJECT, environmentId };
    draftListed = { from: s.hostProjects, environmentId, projects: [...decodeHostProjects(s.hostProjects, environmentId), scratch] };
  }
  return draftListed.projects;
}
export function useListedProjects(): ReadonlyArray<EnvironmentProject> {
  return useSyncExternalStore(subscribe, listedProjects, listedProjects);
}
export function projectMatchesActiveDraft(
  activeProject: Pick<EnvironmentProject, "id" | "workspaceRoot" | "repositoryIdentity"> | null,
  projects: ReadonlyArray<Pick<WireProject, "id" | "workspaceRoot" | "repositoryIdentity" | "archivedAt" | "deletedAt">>,
): boolean {
  if (!activeProject || activeProject.id === GOAT2_SCRATCH_PROJECT_ID) return true;
  const carry: CarriedProject = {
    repositoryKey: repositoryKeyOf(activeProject.repositoryIdentity),
    folder: folderNameOf(activeProject.workspaceRoot),
    envMode: "local",
    startFromOrigin: false,
    explicit: false,
  };
  return matchCarriedProject(carry, projects as ReadonlyArray<WireProject>) !== null;
}
/** Thread mode publishes the host's projects (subscribe_projects) for the new thread's draft (setGoat2HostProjects). */
export function usePublishHostProjects(projects: ReadonlyArray<WireProject>, unavailable: string | null = null) {
  useEffect(() => { setGoat2HostProjects(projects, unavailable); }, [projects, unavailable]);
}

export function setGoat2HostProjects(projects: ReadonlyArray<WireProject>, unavailable: string | null = null) {
  const changed = projects !== localProjects || unavailable !== localUnavailable;
  localProjects = projects; localUnavailable = unavailable;
  if (state.machine) { if (changed) set({ ...state }); return; }
  const saved = pendingLocalWorkspace;
  if (saved?.namedWorkspace) {
    pendingLocalWorkspace = null;
    // Only restore an explicitly chosen, unchanged folder list. Another window may have
    // deleted the workspace or granted it additional directories while this one was closed.
    const record = readFolderWorkspace(saved.namedWorkspace.id);
    if (!isHostedWeb() && record && JSON.stringify(record.folders) === JSON.stringify(saved.namedWorkspace.folders)) {
      workspaceExplicit = true;
      set({ ...state, hostProjects: projects, projectsUnavailable: unavailable, namedWorkspace: record,
        projectId: null, additionalWorkspaceRoots: [], workspace: LOCAL_WORKSPACE });
      return;
    }
    saveWorkspace(null);
  } else if (saved && unavailable === null) {
    const target = saved.projectId === GOAT2_SCRATCH_PROJECT_ID ? GOAT2_SCRATCH_PROJECT
      : projects.find((project) => project.id === saved.projectId && !project.archivedAt && !project.deletedAt);
    if (target && target.workspaceRoot === saved.projectRoot) {
      pendingLocalWorkspace = null;
      workspaceExplicit = saved.explicit;
      set({ ...state, hostProjects: projects, projectsUnavailable: null, projectId: target.id as ProjectId,
        additionalWorkspaceRoots: saved.roots, workspace: saved.workspace });
      return;
    }
  }
  if (projects === state.hostProjects && unavailable === state.projectsUnavailable) return;
  const before = newThreadProject(state).id;
  set({ ...state, hostProjects: projects, projectsUnavailable: unavailable });
  // A loaded/changed project (or updated project defaultThreadEnvMode while untouched) seeds the draft workspace from
  // the project's defaultThreadEnvMode (ProjectsSettingsPage.tsx:467-489).
  if (state.namedWorkspace) return;
  const after = newThreadProject(state);
  const desired = defaultWorkspaceForProject(after);
  if (after.id !== before) {
    workspaceExplicit = false;
    if (!sameWorkspace(state.workspace, desired)) set({ ...state, workspace: desired });
  } else if (!workspaceExplicit && !sameWorkspace(state.workspace, desired)) {
    set({ ...state, workspace: desired });
  }
}

/** Targets the new thread at a project (v1 useNewThreadHandler / setLogicalProjectDraftThreadId). */
export function targetNewThread(projectRef: ScopedProjectRef, logicalProjectKey: string | null = null, keepMachine = false) {
  // v1 opens the target project's own draft (DraftHeroHeadline.tsx:189-201), whose workspace starts from the project's
  // defaults: GOAT 2's one draft seeds its workspace from defaultThreadEnvMode whenever the effective project changes.
  const before = newThreadProject(state).id;
  // A project chosen by hand replaces the one a machine switch was carrying.
  carriedProject = null;
  const keep = keepMachine || (state.machine !== null && projectRef.environmentId === state.machine.nodeId);
  if (!state.machine || !keep) writePersistedLastUsedProjectId(projectRef.projectId);
  const nextBase = { ...state, namedWorkspace: null, ...(!keep && state.machine ? { machine: null, machineRevision: state.machineRevision + 1, hostProjects: localProjects, remoteProviders: null, worktreeProjectIds: [], remoteAddProject: null, projectsUnavailable: localUnavailable } : {}), projectId: projectRef.projectId, logicalProjectKey };
  const after = newThreadProject(nextBase);
  const effectiveLogicalKey =
    logicalProjectKey ??
    (state.logicalProjectKey && projectBelongsToGroupKey(after, state.logicalProjectKey)
      ? state.logicalProjectKey
      : null);
  const next = { ...nextBase, logicalProjectKey: effectiveLogicalKey };
  if (effectiveLogicalKey) {
    recordGroupTarget(effectiveLogicalKey, {
      machineNodeId: next.machine?.nodeId ?? null,
      machineName: next.machine?.name ?? null,
      projectId: after.id === GOAT2_SCRATCH_PROJECT_ID ? null : String(after.id),
      workspaceRoot: after.id === GOAT2_SCRATCH_PROJECT_ID ? null : after.workspaceRoot,
    });
  }
  if (!state.namedWorkspace && after.id === before && next.machine?.nodeId === state.machine?.nodeId) {
    set(next);
  } else {
    workspaceExplicit = false;
    set({ ...next, workspace: next.machine && !next.worktreeProjectIds.includes(after.id) ? LOCAL_WORKSPACE : defaultWorkspaceForProject(after) });
  }
  persistLocalWorkspace();
}
export function setNewWorktreesStartFromOrigin(value: boolean | undefined): void {
  newWorktreesStartFromOrigin = value ?? true;
  if (!workspaceExplicit && state.workspace.envMode === "worktree") {
    const startFromOrigin = resolveNewDraftStartFromOrigin({ envMode: "worktree", newWorktreesStartFromOrigin });
    if (state.workspace.startFromOrigin !== startFromOrigin) {
      set({ ...state, workspace: { ...state.workspace, startFromOrigin } });
    }
  }
}
/** v1's env mode change for a draft (useComposerSelection.ts:251-263): New worktree takes startFromOrigin from the
 * newWorktreesStartFromOrigin setting and drops a worktree path. */
export function chooseNewThreadEnvMode(envMode: "local" | "worktree") {
  if (envMode === "worktree" && state.machine && !state.worktreeProjectIds.includes(newThreadProject(state).id)) return;
  workspaceExplicit = true;
  setNewThreadWorkspace({
    envMode,
    startFromOrigin: resolveNewDraftStartFromOrigin({ envMode, newWorktreesStartFromOrigin }),
    ...(envMode === "worktree" ? { worktreePath: null } : state.machine ? { branch: null, worktreePath: null } : {}),
  });
}
/** v1 drops the draft after a send: the next new thread starts from the project's default workspace mode again, and its
 * details card opens again (v1 keys the card's visibility by draft, rightPanelStore.ts:1147 removeThread). */
export function resetNewThreadWorkspace() {
  if (state.additionalWorkspaceRoots.length) set({ ...state, additionalWorkspaceRoots: [] });
  useRightPanelStore.getState().removeThread({ environmentId: GOAT2_ENVIRONMENT_ID, threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId });
  if (state.namedWorkspace) {
    const saved = readFolderWorkspace(state.namedWorkspace.id);
    // Finishing this chat starts a fresh draft. Reuse only the scope the user had
    // selected; another window could have removed the group or changed its roots.
    if (!saved || JSON.stringify(saved.folders) !== JSON.stringify(state.namedWorkspace.folders)) selectFolderWorkspace(null);
    else if (saved.name !== state.namedWorkspace.name) selectFolderWorkspace(saved);
    return;
  }
  const current = newThreadProject(state);
  if (!state.machine) writePersistedLastUsedProjectId(current.id);
  workspaceExplicit = false;
  const desired = defaultWorkspaceForProject(current);
  if (!state.machine && !sameWorkspace(state.workspace, desired)) set({ ...state, workspace: desired });
  beginNewThreadDraft({ intent: "default" });
  pendingLocalWorkspace = null;
  saveWorkspace(null);
}
/** v1 setDraftThreadContext for the new thread's workspace (only the keys given change). */
export function setNewThreadWorkspace(patch: Partial<NewThreadWorkspace>) {
  if (state.namedWorkspace) return;
  workspaceExplicit = true;
  const workspace: { -readonly [K in keyof NewThreadWorkspace]: NewThreadWorkspace[K] } = { ...state.workspace };
  if (patch.envMode !== undefined) workspace.envMode = patch.envMode;
  if (patch.branch !== undefined) workspace.branch = patch.branch;
  if (patch.worktreePath !== undefined) workspace.worktreePath = patch.worktreePath;
  if (patch.startFromOrigin !== undefined) workspace.startFromOrigin = patch.startFromOrigin;
  set({ ...state, workspace });
  persistLocalWorkspace();
}

/** The project the new thread starts in: the session-chosen one, else the persisted last-used project
 * (localStorage goat:last-used-project:v1, matching v1 useHandleNewThread.ts:538-567), else the newest host project by
 * updatedAt, else no project. */
export function newThreadProject(s: NewThreadDraftState = state): EnvironmentProject {
  const projects = draftProjects(s);
  if (s.namedWorkspace && !s.machine) {
    const primary = s.namedWorkspace.folders[0];
    return projects.find((project) => primary && workspaceFolderKey(project.workspaceRoot) === workspaceFolderKey(primary)) ?? GOAT2_SCRATCH_PROJECT;
  }
  const chosen = s.projectId === null ? null : projects.find((p) => p.id === s.projectId);
  if (chosen) return chosen;
  const persisted = readPersistedLastUsedProjectId();
  if (persisted !== null) {
    const restored = projects.find(
      (p) =>
        p.id !== GOAT2_SCRATCH_PROJECT_ID &&
        (p.id === persisted || `${p.environmentId}:${p.id}` === persisted),
    );
    if (restored) return restored;
  }
  const newest = projects.filter((p) => p.id !== GOAT2_SCRATCH_PROJECT_ID).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0];
  const scratch = projects.find((p) => p.id === GOAT2_SCRATCH_PROJECT_ID) ?? GOAT2_SCRATCH_PROJECT;
  return newest ?? scratch;
}
export function localNewThreadProject(): EnvironmentProject {
  return state.machine ? newThreadProject({ ...state, machine: null, hostProjects: localProjects, projectId: localDraftTarget?.projectId ?? null }) : newThreadProject();
}
/** start_thread's cwd for the new thread: the project's folder, none without a project. */
export function newThreadCwd(s: NewThreadDraftState = state): string | undefined {
  if (s.namedWorkspace && !s.machine) return s.namedWorkspace.folders[0];
  const project = newThreadProject(s);
  return project.id === GOAT2_SCRATCH_PROJECT_ID ? undefined : project.workspaceRoot;
}
/** A new worktree gets a new cwd at start, so the original checkout can be an extra folder. */
export function newThreadPrimaryFolder(draft: NewThreadDraftState = state): string | undefined {
  return draft.workspace.worktreePath ?? (draft.workspace.envMode === "worktree" ? undefined : newThreadCwd(draft));
}

/** A workspace selects explicit local paths. A registered primary still contributes its project ID and model. */
export function selectFolderWorkspace(namedWorkspace: FolderWorkspace | null) {
  if (state.machine || isHostedWeb()) return;
  carriedProject = null;
  workspaceExplicit = namedWorkspace !== null;
  const next = { ...state, namedWorkspace, additionalWorkspaceRoots: [] };
  set({ ...next, workspace: namedWorkspace ? LOCAL_WORKSPACE : defaultWorkspaceForProject(newThreadProject(next)) });
  persistLocalWorkspace();
}

/** A folder that becomes the primary working directory is already in the session. */
export function additionalNewThreadRoots(draft: NewThreadDraftState = state): string[] {
  if (draft.namedWorkspace && !draft.machine) return draft.namedWorkspace.folders.slice(1);
  if (!draft.additionalWorkspaceRoots.length) return [];
  const cwd = newThreadPrimaryFolder(draft);
  const primary = cwd && workspaceFolderKey(cwd);
  return draft.additionalWorkspaceRoots.filter((path) =>
    !primary || workspaceFolderKey(path) !== primary);
}

export function addNewThreadFolders(paths: readonly string[]) {
  if (state.machine) return;
  const roots = additionalNewThreadRoots();
  const primary = newThreadPrimaryFolder();
  const seen = new Set([...roots, ...(primary ? [primary] : [])].map(workspaceFolderKey));
  for (const path of paths) {
    const key = workspaceFolderKey(path);
    if (!isAbsolutePath(path) || seen.has(key)) continue;
    seen.add(key);
    roots.push(path);
  }
  set({ ...state, additionalWorkspaceRoots: roots });
  persistLocalWorkspace();
}

export function removeNewThreadFolder(path: string) {
  set({ ...state, additionalWorkspaceRoots: state.additionalWorkspaceRoots.filter((root) => root !== path) });
  persistLocalWorkspace();
}

/** The draft session v1 reads (composerDraftStore getDraftSession). */
// One object per draft state and project list: the draft store is a zustand store (P3-D), and a selector returning a
// fresh object on every read would loop useSyncExternalStore.
let sessionCache: { readonly from: NewThreadDraftState; readonly projects: ReadonlyArray<EnvironmentProject>; readonly session: ReturnType<typeof buildSession> } | null = null;
export function newThreadDraftSession() {
  const projects = draftProjects();
  if (sessionCache?.from !== state || sessionCache.projects !== projects) sessionCache = { from: state, projects, session: buildSession() };
  return sessionCache.session;
}
function buildSession() {
  const project = newThreadProject();
  // No thread exists yet: the draft's own id stands in for v1's draft thread id (toast.tsx routes a draft by it).
  return { environmentId: draftEnvironmentId(state), threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId, projectId: project.id, logicalProjectKey: state.logicalProjectKey ?? project.id, promotedTo: null, ...state.workspace, sshDestination: null };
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
  // Until the picker resolves a listed ref (or when remote refs are unavailable), HEAD means the current branch.
  if (envMode === "worktree") return { type: "worktree", baseRef: branch ?? "HEAD", startFromOrigin };
  if (s.machine) return undefined;
  return branch === null ? undefined : { type: "root", branch };
}
