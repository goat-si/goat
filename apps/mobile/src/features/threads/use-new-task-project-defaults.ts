import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import { isScratchProject } from "@goat2/client-runtime/state/projects";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import {
  DEFAULT_SERVER_SETTINGS,
  GOAT_PROJECT_FILE_NAME,
  type ProjectReadFileResult,
  type ServerConfig,
} from "@goat2/contracts";
import { resolveNewThreadEnvMode, resolveProjectSettings } from "@goat2/shared/projectSettings";
import { parseGoatProjectFile } from "@goat2/shared/goatProjectFile";
import { goatProjectFileReadPath } from "@goat2/client-runtime/goat-project-file";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useEnvironmentPresentation } from "../../state/presentation";
import { useProjectHasThreads } from "../../state/project-has-threads";
import { projectEnvironment } from "../../state/projects";
import { useEnvironmentQuery } from "../../state/query";
import { environmentSession } from "../../state/session";

type WorkspaceMode = "local" | "worktree";

/**
 * fleet: the project is on a machine of a paired host's fleet. Its models come from that config, and nothing is read
 * from its folder (the paired host's files at that path are another checkout; no file read reaches that machine here).
 */
export function useNewTaskProjectDefaults(
  selectedProject: EnvironmentProject | null,
  fleet?: { readonly serverConfig: ServerConfig | null },
) {
  const localProject = fleet === undefined ? selectedProject : null;
  const environmentServerConfig = useEnvironmentServerConfig(localProject?.environmentId ?? null);
  const selectedEnvironmentServerConfig =
    fleet === undefined ? environmentServerConfig : fleet.serverConfig;
  const isScratchDraft =
    selectedProject !== null &&
    isScratchProject(selectedProject, selectedEnvironmentServerConfig?.scratchWorkspaceRoot);
  const fileAccessSession = useEnvironmentQuery(
    localProject !== null && localProject.workspaceRoot !== ""
      ? environmentSession.sessionStateAtom(localProject.environmentId)
      : null,
  );
  const fileEnvironment = useEnvironmentPresentation(localProject?.environmentId ?? null);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const { canReadFiles } = fileAccess;
  const fileAccessPending =
    localProject !== null && localProject.workspaceRoot !== "" && fileAccess.isPending;
  const goatProjectFileQuery = useEnvironmentQuery(
    canReadFiles && localProject !== null && localProject.workspaceRoot !== ""
      ? projectEnvironment.readFile({
          environmentId: localProject.environmentId,
          input: {
            cwd: localProject.workspaceRoot,
            relativePath: GOAT_PROJECT_FILE_NAME,
            allowMissing: true,
          },
        })
      : null,
  );
  const projectFilePath = goatProjectFileReadPath(
    goatProjectFileQuery.data,
    goatProjectFileQuery.cause,
    goatProjectFileQuery.isPending,
  );
  const legacyProjectFileQuery = useEnvironmentQuery(
    canReadFiles &&
      localProject !== null &&
      localProject.workspaceRoot !== "" &&
      projectFilePath !== GOAT_PROJECT_FILE_NAME
      ? projectEnvironment.readFile({
          environmentId: localProject.environmentId,
          input: { cwd: localProject.workspaceRoot, relativePath: projectFilePath },
        })
      : null,
  );
  const goatProjectFileData = (
    projectFilePath === GOAT_PROJECT_FILE_NAME
      ? goatProjectFileQuery.data
      : legacyProjectFileQuery.data
  ) as ProjectReadFileResult | null;
  const goatProjectFile =
    goatProjectFileData === null ||
    goatProjectFileData.exists === false ||
    goatProjectFileData.truncated
      ? null
      : parseGoatProjectFile(goatProjectFileData.contents);
  const projectSettings = resolveProjectSettings(
    selectedEnvironmentServerConfig?.settings ?? DEFAULT_SERVER_SETTINGS,
    selectedProject?.id ?? null,
    selectedProject,
    goatProjectFile,
  );
  const canChooseWorkspace = !isScratchDraft;
  const selectedProjectHasThreads = useProjectHasThreads(selectedProject);
  const defaultWorkspaceMode: WorkspaceMode = canChooseWorkspace
    ? resolveNewThreadEnvMode({
        projectSettings,
        workspaceRoot: selectedProject?.workspaceRoot ?? null,
        newProjectsRoot: selectedEnvironmentServerConfig?.newProjectsRoot,
        projectHasThreads: selectedProjectHasThreads,
      })
    : "local";
  // Do not persist the provisional workspace default while goat.json is loading; it would override
  // the file's eventual default.
  const defaultWorkspaceModeSettled =
    projectSettings.sources.defaultThreadEnvMode !== "environment" ||
    (!goatProjectFileQuery.isPending && !legacyProjectFileQuery.isPending && !fileAccessPending);
  return {
    serverConfig: selectedEnvironmentServerConfig,
    isScratch: isScratchDraft,
    projectSettings,
    defaultWorkspaceMode,
    defaultWorkspaceModeSettled,
  };
}
