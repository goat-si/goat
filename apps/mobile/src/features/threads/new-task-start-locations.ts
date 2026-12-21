import { GOAT2_NO_PROJECT_ROOT } from "@goat2/contracts-rs";
import { EnvironmentId, ProjectId } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { trimEndChars } from "@goat2/client/linear-text";
import { useSyncExternalStore } from "react";

import { NO_PROJECT_START_LOCATION_ID } from "../../lib/initialThreadProject";
export { NO_PROJECT_START_LOCATION_ID };

const PREFIX = "goat2-folder:";
const epoch = "1970-01-01T00:00:00.000Z";

export function noProjectStartLocation(environmentId: string): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environmentId),
    id: ProjectId.make(NO_PROJECT_START_LOCATION_ID),
    title: "No project",
    workspaceRoot: GOAT2_NO_PROJECT_ROOT,
    isScratch: true,
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: epoch,
    updatedAt: epoch,
  };
}
export function normalizeStartFolderPath(
  raw: string,
): { ok: true; path: string } | { ok: false; reason: "empty" | "not_absolute" } {
  const value = raw.trim();
  if (!value) return { ok: false, reason: "empty" };
  if (
    !value.startsWith("/") &&
    value !== "~" &&
    !/^~[/\\]/.test(value) &&
    !/^[a-zA-Z]:[/\\]/.test(value) &&
    !/^\\\\[^\\/]+[/\\][^\\/]+/.test(value)
  )
    return { ok: false, reason: "not_absolute" };
  const driveRoot = /^([a-zA-Z]:)([/\\])[/\\]*$/.exec(value);
  const path = driveRoot ? value.slice(0, 3) : value === "/" ? value : trimEndChars(value, "/\\");
  return { ok: true, path: path || "/" };
}
export function folderStartLocation(environmentId: string, path: string): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environmentId),
    id: ProjectId.make(PREFIX + path),
    title: /^([a-zA-Z]:)?[/\\]+$/.test(path)
      ? path
      : (path.split(/[/\\]/).filter(Boolean).at(-1) ?? path),
    workspaceRoot: path,
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: epoch,
    updatedAt: epoch,
  };
}
export function startLocationFromRef(
  ref: { environmentId: string; projectId: string } | null | undefined,
): EnvironmentProject | null {
  if (!ref || !ref.projectId.startsWith(PREFIX)) return null;
  const path = ref.projectId.slice(PREFIX.length);
  if (path === GOAT2_NO_PROJECT_ROOT) return noProjectStartLocation(ref.environmentId);
  const normalized = normalizeStartFolderPath(path);
  return normalized.ok && normalized.path === path
    ? folderStartLocation(ref.environmentId, path)
    : null;
}
let locations: ReadonlyArray<EnvironmentProject> = [];
const listeners = new Set<() => void>();
export function mergeNewTaskStartLocations(
  projects: ReadonlyArray<EnvironmentProject>,
  additions: ReadonlyArray<EnvironmentProject>,
): ReadonlyArray<EnvironmentProject> {
  const result = [...projects];
  for (const project of additions)
    if (!result.some((p) => p.environmentId === project.environmentId && p.id === project.id))
      result.push(project);
  return result;
}
export function rememberNewTaskStartLocation(project: EnvironmentProject): void {
  if (locations.some((p) => p.environmentId === project.environmentId && p.id === project.id))
    return;
  locations = [...locations, project];
  for (const listener of listeners) listener();
}
export const readNewTaskStartLocations = () => locations;
export function useNewTaskStartLocations() {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    readNewTaskStartLocations,
    readNewTaskStartLocations,
  );
}
