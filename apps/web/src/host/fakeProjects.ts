// Demo host projects (C5-15): create_project, update_project, delete_project and open_project_folder against the demo's
// in-memory projects, with the refusal tags the frames document (crates/goat2-contracts subscribe.rs CreateProject).
// goat2-host's projects module normalizes a root on disk (crates/goat2-host/src/projects/paths.rs: real path, same
// folder by inode); the demo has no disk, so it compares folders as v1's open-workspace client does (findProjectByPath
// with normalizeProjectPathForComparison) and titles a new project with v1's inferProjectTitleFromPath, copied below
// from v1 @916b5ccc1b2 (docs/PROVENANCE.md).
// Without a disk the demo treats every folder as present, so it never answers unavailable / project_operation (a
// missing or non-directory folder on the real host). demoFolderExists (fakeWorkspace.ts) covers paths inside the demo
// workspace tree, not project folders, so it is not used here.
import type { Project } from "@goat2/contracts-rs";
import type { ClientFrame, CommandError, CommandValue } from "./wire.ts";

type Frame<T extends ClientFrame["type"]> = Extract<ClientFrame, { type: T }>;
/** A command's answer; changed: the live project list differs, so the projects feed is sent again. */
export type ProjectOutcome = { value: CommandValue; changed: boolean } | { error: CommandError };

// v1 packages/shared/src/path.ts:1-7, 38-66 (verbatim).
function isWindowsDrivePath(value: string): boolean {
  return /^[a-zA-Z]:([/\\]|$)/.test(value);
}
function isUncPath(value: string): boolean {
  return value.startsWith("\\\\");
}
function isRootPath(value: string): boolean {
  // Bare C: means the current directory on C, not its root; require the drive separator.
  return value === "/" || value === "\\" || /^[a-zA-Z]:[/\\]$/.test(value);
}
function trimTrailingPathSeparators(value: string): string {
  if (value.length === 0 || isRootPath(value)) {
    return value;
  }
  const trimmed = value.startsWith("/")
    ? value.replace(/\/+$/g, "")
    : value.replace(/[\\/]+$/g, "");
  if (trimmed.length === 0) {
    return value;
  }
  return /^[a-zA-Z]:$/.test(trimmed) ? `${trimmed}\\` : trimmed;
}
export function normalizeProjectPathForDispatch(value: string): string {
  return trimTrailingPathSeparators(value.trim());
}
export function normalizeProjectPathForComparison(value: string): string {
  const normalized = normalizeProjectPathForDispatch(value);
  if (isWindowsDrivePath(normalized) || isUncPath(normalized)) {
    return normalized.replaceAll("/", "\\").toLowerCase();
  }
  return normalized;
}

// v1 packages/client-runtime/src/state/projects.ts:39-41, 50-78, 149-157 (verbatim).
function splitPathSegments(value: string, separator: "/" | "\\"): string[] {
  return value.split(separator === "/" ? /\/+/ : /[\\/]+/).filter(Boolean);
}
function splitAbsolutePath(value: string): {
  root: string;
  separator: "/" | "\\";
  segments: string[];
} | null {
  if (isWindowsDrivePath(value)) {
    const root = `${value.slice(0, 2)}\\`;
    const segments = splitPathSegments(value.slice(root.length), "\\");
    return { root, separator: "\\", segments };
  }
  if (isUncPath(value)) {
    const segments = splitPathSegments(value, "\\");
    const [server, share, ...rest] = segments;
    if (!server || !share) return null;
    return {
      root: `\\\\${server}\\${share}\\`,
      separator: "\\",
      segments: rest,
    };
  }
  if (value.startsWith("/")) {
    return {
      root: "/",
      separator: "/",
      segments: splitPathSegments(value.slice(1), "/"),
    };
  }
  return null;
}
export function inferProjectTitleFromPath(value: string): string {
  const normalized = normalizeProjectPathForDispatch(value);
  const absolutePath = splitAbsolutePath(normalized);
  if (absolutePath) {
    return absolutePath.segments.findLast(Boolean) ?? normalized;
  }
  const segments = normalized.split(/[/\\]/);
  return segments.findLast(Boolean) ?? normalized;
}

// ------------------------------------------------------------ commands
const refuse = (code: CommandError["code"], reason: string, message: string): ProjectOutcome =>
  ({ error: { code, reason, message, retryable: false } });
const notFound = () => refuse("not_found", "project_not_found", "No such project.");
const conflict = () => refuse("conflict", "project_conflict", "Another project already has this folder.");

function liveIndex(projects: Project[], id: string): number {
  return projects.findIndex((p) => p.id === id && p.deletedAt === null);
}
function folderOwner(projects: Project[], root: string): number {
  const key = normalizeProjectPathForComparison(root);
  return projects.findIndex((p) => p.deletedAt === null && normalizeProjectPathForComparison(p.workspaceRoot) === key);
}
function newProject(projects: Project[], newId: () => string, fields: Pick<Project, "title" | "workspaceRoot" | "defaultModelSelection" | "scripts">, now: string): Project {
  const project: Project = { id: newId(), ...fields, createdAt: now, updatedAt: now, deletedAt: null };
  projects.push(project);
  return project;
}

export function createProject(projects: Project[], f: Frame<"create_project">, now: string, newId: () => string): ProjectOutcome {
  // goat2-host makes a title-only project's repository in its projects folder; the demo has no disk.
  if (f.workspaceRoot === undefined) return refuse("unavailable", "not_available", "The demo host cannot make a project folder. Choose a folder.");
  const workspaceRoot = normalizeProjectPathForDispatch(f.workspaceRoot);
  if (folderOwner(projects, workspaceRoot) >= 0) return conflict();
  const project = newProject(projects, newId, {
    title: f.title, workspaceRoot, defaultModelSelection: f.defaultModelSelection ?? null, scripts: f.scripts ?? [],
  }, now);
  return { value: { projectCreated: project }, changed: true };
}

/** Records are replaced, never changed in place: frames already sent keep the values they had. */
export function updateProject(projects: Project[], f: Frame<"update_project">, now: string): ProjectOutcome {
  const i = liveIndex(projects, f.projectId);
  if (i < 0) return notFound();
  const next: Project = { ...projects[i]!, updatedAt: now };
  if (f.workspaceRoot !== undefined) {
    const owner = folderOwner(projects, f.workspaceRoot);
    if (owner >= 0 && owner !== i) return conflict();
    next.workspaceRoot = normalizeProjectPathForDispatch(f.workspaceRoot);
  }
  if (f.title !== undefined) { next.title = f.title; next.hasCustomTitle = true; }
  if (f.defaultModelSelection !== undefined) next.defaultModelSelection = f.defaultModelSelection;
  if (f.autoPull !== undefined) next.autoPull = f.autoPull;
  if (f.projectIcon === null) delete next.projectIcon; else if (f.projectIcon !== undefined) next.projectIcon = f.projectIcon;
  if (f.faviconPath === null) delete next.faviconPath; else if (f.faviconPath !== undefined) next.faviconPath = f.faviconPath;
  if (f.defaultThreadEnvMode === null) delete next.defaultThreadEnvMode;
  else if (f.defaultThreadEnvMode !== undefined) next.defaultThreadEnvMode = f.defaultThreadEnvMode;
  if (f.scripts !== undefined) next.scripts = f.scripts;
  const repositoryActionsEnabled = (f as typeof f & { repositoryActionsEnabled?: boolean }).repositoryActionsEnabled;
  if (repositoryActionsEnabled !== undefined) Object.assign(next, { repositoryActionsEnabled });
  if (f.pinned === false) delete next.pinnedAt; else if (f.pinned) next.pinnedAt ??= now;
  if (f.archived === false) delete next.archivedAt; else if (f.archived) next.archivedAt ??= now;
  projects[i] = next;
  return { value: { project: next }, changed: true };
}

/** threadIds: the project's threads. Refused without force when it has any; the caller deletes them on success. */
export function deleteProject(projects: Project[], f: Frame<"delete_project">, threadIds: string[], now: string): ProjectOutcome {
  const i = liveIndex(projects, f.projectId);
  if (i < 0) return notFound();
  if (threadIds.length > 0 && f.force !== true) {
    return refuse("failed_precondition", "project_not_empty", "This project has threads. Delete them with it to go on.");
  }
  const deleted: Project = { ...projects[i]!, updatedAt: now, deletedAt: now };
  projects[i] = deleted;
  return { value: { project: deleted }, changed: true };
}

/** The folder's live project (unarchived when archived, as v1's open-workspace does), or a new one titled after it. */
export function openProjectFolder(projects: Project[], f: Frame<"open_project_folder">, now: string, newId: () => string): ProjectOutcome {
  const i = folderOwner(projects, f.workspaceRoot);
  if (i >= 0) {
    const found = projects[i]!;
    if (found.archivedAt == null) return { value: { projectOpened: { project: found, created: false } }, changed: false };
    const { archivedAt: _archived, ...rest } = found;
    const project: Project = { ...rest, updatedAt: now };
    projects[i] = project;
    return { value: { projectOpened: { project, created: false } }, changed: true };
  }
  const workspaceRoot = normalizeProjectPathForDispatch(f.workspaceRoot);
  const project = newProject(projects, newId, {
    title: inferProjectTitleFromPath(workspaceRoot), workspaceRoot, defaultModelSelection: null, scripts: [],
  }, now);
  return { value: { projectOpened: { project, created: true } }, changed: true };
}
