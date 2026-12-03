import {
  OrchestrationDispatchCommandError,
  Project,
  ProjectCreateFromThreadResult,
  ProjectCreateNewResult,
  ProjectMutationError,
  ProjectWriteFileError,
  WS_METHODS,
  type ModelSelection as V1ModelSelection,
  type ProjectCreateFromThreadInput,
  type ProjectCreateNewInput,
  type ProjectFileFailure,
  type ProjectIconOverride,
  type ProjectMutation,
  type ProjectScript,
  type ProjectWriteFileInput,
  type ProjectWriteFileResult,
} from "@goat/contracts";
import type {
  ClosedModelSelection,
  KnownProjectIcon,
  Project as Goat2Project,
  ProjectScript as Goat2ProjectScript,
  WorkspaceTextFormat,
} from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { wireThread } from "./remoteThreadIdentity.ts";
import {
  getGoat2ThreadCwd,
  recordGoat2ProjectRoot,
  removeGoat2ProjectRoot,
  type Goat2Wire,
} from "./threadRegistry.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
} from "./wire.ts";

const KNOWN_FILE_FAILURES: ReadonlySet<string> = new Set<ProjectFileFailure>([
  "workspace_path_outside_root",
  "resolved_path_outside_root",
  "path_not_file",
  "binary_file",
  "changed_on_disk",
  "deleted_on_disk",
  "unsupported_text_format",
  "workspace_binding_invalid",
  "operation_failed",
]);

function wireDetail(error: unknown, fallback: string): string {
  if (error instanceof Goat2CommandError) {
    if (
      error.code === "not_allowed" ||
      error.code === "unsupported" ||
      error.reason === "not_allowed" ||
      error.reason === "not_available"
    ) {
      return error.message || "This operation is not supported on this connection";
    }
    return error.message || fallback;
  }
  if (error instanceof Goat2WireError) {
    return error.message || fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return error.reason || fallback;
  }
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  return fallback;
}

function toClosedModelSelection(
  selection: V1ModelSelection | null,
): ClosedModelSelection | null {
  if (selection === null) return null;
  return {
    instanceId: selection.instanceId,
    model: selection.model,
    ...(selection.options !== undefined
      ? { options: selection.options.map((opt) => ({ id: opt.id, value: opt.value })) }
      : {}),
  };
}

function toGoat2Scripts(scripts: ReadonlyArray<ProjectScript>): Array<Goat2ProjectScript> {
  return scripts.map((script) => ({
    id: script.id,
    name: script.name,
    command: script.command,
    icon: script.icon,
    runOnWorktreeCreate: script.runOnWorktreeCreate,
    ...(script.runOnSettle !== undefined ? { runOnSettle: script.runOnSettle } : {}),
    ...(script.stopOnSettle !== undefined ? { stopOnSettle: script.stopOnSettle } : {}),
    ...(script.runAsCheck !== undefined ? { runAsCheck: script.runAsCheck } : {}),
    ...(script.checkInSharedCheckout !== undefined
      ? { checkInSharedCheckout: script.checkInSharedCheckout }
      : {}),
    ...(script.async !== undefined ? { async: script.async } : {}),
    ...(script.previewUrl !== undefined ? { previewUrl: script.previewUrl } : {}),
    ...(script.autoOpenPreview !== undefined ? { autoOpenPreview: script.autoOpenPreview } : {}),
  }));
}

function toKnownProjectIcon(icon: ProjectIconOverride | null): KnownProjectIcon | null {
  if (icon === null) return null;
  if (icon.kind === "lucide") return { kind: "lucide", name: icon.name, color: icon.color };
  if (icon.kind === "emoji") return { kind: "emoji", emoji: icon.emoji };
  return { kind: "monogram", text: icon.text, color: icon.color };
}

function toV1Project(project: Goat2Project): Project {
  return Schema.decodeUnknownSync(Project)({
    ...project,
    defaultModelSelection: project.defaultModelSelection
      ? {
          ...project.defaultModelSelection,
          options: project.defaultModelSelection.options ?? undefined,
        }
      : null,
  });
}

export function mutateGoat2Project(
  wire: Goat2Wire,
  input: ProjectMutation,
): Effect.Effect<Project, ProjectMutationError> {
  const run =
    input.type === "project.create"
      ? wire
          .command(
            {
              type: "create_project",
              title: input.title,
              workspaceRoot: input.workspaceRoot,
              ...(input.createWorkspaceRootIfMissing !== undefined
                ? { createWorkspaceRootIfMissing: input.createWorkspaceRootIfMissing }
                : {}),
              ...(input.defaultModelSelection !== undefined
                ? { defaultModelSelection: toClosedModelSelection(input.defaultModelSelection) }
                : {}),
              ...(input.scripts !== undefined ? { scripts: toGoat2Scripts(input.scripts) } : {}),
            },
            { clientRequestId: input.commandId },
          )
          .pipe(Effect.map((value) => value?.projectCreated ?? value?.project))
      : input.type === "project.update"
        ? wire
            .command(
              {
                type: "update_project",
                projectId: input.projectId,
                ...(input.title !== undefined ? { title: input.title } : {}),
                ...(input.workspaceRoot !== undefined
                  ? { workspaceRoot: input.workspaceRoot }
                  : {}),
                ...(input.defaultModelSelection !== undefined
                  ? { defaultModelSelection: toClosedModelSelection(input.defaultModelSelection) }
                  : {}),
                ...(input.autoPull !== undefined ? { autoPull: input.autoPull } : {}),
                ...(input.projectIcon !== undefined
                  ? { projectIcon: toKnownProjectIcon(input.projectIcon) }
                  : {}),
                ...(input.faviconPath !== undefined ? { faviconPath: input.faviconPath } : {}),
                ...(input.defaultThreadEnvMode !== undefined
                  ? { defaultThreadEnvMode: input.defaultThreadEnvMode }
                  : {}),
                ...(input.scripts !== undefined ? { scripts: toGoat2Scripts(input.scripts) } : {}),
                ...(input.pinned !== undefined ? { pinned: input.pinned } : {}),
                ...(input.archived !== undefined ? { archived: input.archived } : {}),
              },
              { clientRequestId: input.commandId },
            )
            .pipe(Effect.map((value) => value?.project))
        : wire
            .command(
              {
                type: "delete_project",
                projectId: input.projectId,
                ...(input.force !== undefined ? { force: input.force } : {}),
              },
              { clientRequestId: input.commandId },
            )
            .pipe(Effect.map((value) => value?.project));

  return run.pipe(
    Effect.flatMap((project) => {
      if (!project) {
        return Effect.fail(
          new ProjectMutationError({
            commandId: input.commandId,
            message: "Host did not return a project record",
          }),
        );
      }
      if (input.type === "project.delete") removeGoat2ProjectRoot(wire, project.id);
      else recordGoat2ProjectRoot(wire, project.id, project.workspaceRoot);
      return Effect.sync(() => toV1Project(project));
    }),
    Effect.mapError((error) =>
      error instanceof ProjectMutationError
        ? error
        : new ProjectMutationError({
            commandId: input.commandId,
            message: wireDetail(error, "Project mutation failed"),
            cause: error,
          }),
    ),
  );
}

export function createNewGoat2Project(
  wire: Goat2Wire,
  input: ProjectCreateNewInput,
): Effect.Effect<ProjectCreateNewResult, OrchestrationDispatchCommandError> {
  return wire.command({ type: "create_project", title: input.name }).pipe(
    Effect.flatMap((value) => {
      const created = value?.projectCreated;
      const project = created ?? value?.project;
      if (!project) {
        return Effect.fail(
          new OrchestrationDispatchCommandError({
            message: "Host did not return a created project",
          }),
        );
      }
      recordGoat2ProjectRoot(wire, project.id, project.workspaceRoot);
      return Effect.sync(() =>
        Schema.decodeUnknownSync(ProjectCreateNewResult)({
          projectId: project.id,
          workspaceRoot: project.workspaceRoot,
          ...(created?.commitError ? { commitError: created.commitError } : {}),
        }),
      );
    }),
    Effect.mapError((error) =>
      error instanceof OrchestrationDispatchCommandError
        ? error
        : new OrchestrationDispatchCommandError({
            message: wireDetail(error, "Failed to create project"),
            cause: error,
          }),
    ),
  );
}

export function openGoat2ProjectFolder(
  wire: Goat2Wire,
  input: { readonly workspaceRoot: string; readonly clientRequestId?: string },
) {
  return wire
    .command(
      { type: "open_project_folder", workspaceRoot: input.workspaceRoot },
      input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
    )
    .pipe(
      Effect.tap((value) =>
        Effect.sync(() => {
          const opened = value?.projectOpened?.project;
          if (opened) recordGoat2ProjectRoot(wire, opened.id, opened.workspaceRoot);
        }),
      ),
    );
}

export function createGoat2ProjectFromThread(
  wire: Goat2Wire,
  input: ProjectCreateFromThreadInput,
): Effect.Effect<ProjectCreateFromThreadResult, OrchestrationDispatchCommandError> {
  const cwd = getGoat2ThreadCwd(wire, input.threadId);
  if (cwd === undefined) {
    return Effect.fail(
      new OrchestrationDispatchCommandError({
        message: "Thread workspace folder is unknown",
      }),
    );
  }
  return openGoat2ProjectFolder(wire, { workspaceRoot: cwd }).pipe(
    Effect.flatMap((value) => {
      const project = value?.projectOpened?.project ?? value?.project;
      if (!project) {
        return Effect.fail(
          new OrchestrationDispatchCommandError({
            message: "Host did not return an opened project",
          }),
        );
      }
      return Effect.sync(() =>
        Schema.decodeUnknownSync(ProjectCreateFromThreadResult)({ projectId: project.id }),
      );
    }),
    Effect.mapError((error) =>
      error instanceof OrchestrationDispatchCommandError
        ? error
        : new OrchestrationDispatchCommandError({
            message: wireDetail(error, "Failed to open project folder"),
            cause: error,
          }),
    ),
  );
}

function mapWriteFailure(error: unknown): ProjectFileFailure {
  if (error instanceof Goat2CommandError) {
    if (KNOWN_FILE_FAILURES.has(error.reason)) return error.reason as ProjectFileFailure;
    if (error.code === "conflict") return "changed_on_disk";
    if (error.reason === "outside_workspace") return "workspace_path_outside_root";
  }
  return "operation_failed";
}

function toWireTextFormat(
  format: ProjectWriteFileInput["textFormat"],
): WorkspaceTextFormat | undefined {
  if (format === undefined) return undefined;
  return {
    encoding: format.encoding,
    bom: format.bom,
    lineEnding: format.lineEnding,
  };
}

export function writeGoat2WorkspaceFile(
  wire: Goat2Wire,
  input: ProjectWriteFileInput,
): Effect.Effect<ProjectWriteFileResult, ProjectWriteFileError> {
  if (!input.workspaceBindingToken) {
    return Effect.fail(new ProjectWriteFileError({
      cwd: input.cwd, relativePath: input.relativePath, failure: "workspace_binding_invalid",
    }));
  }
  const textFormat = toWireTextFormat(input.textFormat);
  return wire
    .command({
      type: "workspace_write_file",
      ...wireThread(input.threadId, wire),
      ...(input.machine !== undefined ? { machine: input.machine } : {}),
      cwd: input.cwd,
      relativePath: input.relativePath,
      contents: input.contents,
      ...(input.workspaceBindingToken !== undefined ? { workspaceBindingToken: input.workspaceBindingToken } : {}),
      ...(input.expectedVersion !== undefined ? { expectedVersion: input.expectedVersion } : {}),
      ...(textFormat !== undefined ? { textFormat } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const written = value?.workspaceFileWritten;
        if (!written) {
          return Effect.fail(
            new ProjectWriteFileError({
              cwd: input.cwd,
              relativePath: input.relativePath,
              failure: "operation_failed",
            }),
          );
        }
        return Effect.succeed<ProjectWriteFileResult>({
          relativePath: written.relativePath,
          ...(written.version !== undefined ? { version: written.version } : {}),
        });
      }),
      Effect.mapError((error) =>
        error instanceof ProjectWriteFileError
          ? error
          : new ProjectWriteFileError({
              cwd: input.cwd,
              relativePath: input.relativePath,
              failure: mapWriteFailure(error),
              cause: error,
            }),
      ),
    );
}

export const registerGoat2ProjectMethods = () => ({
  [WS_METHODS.projectsMutate]: (wire: Goat2Wire, input: unknown) =>
    mutateGoat2Project(wire, input as ProjectMutation),
  [WS_METHODS.projectsCreateNew]: (wire: Goat2Wire, input: unknown) =>
    createNewGoat2Project(wire, input as ProjectCreateNewInput),
  [WS_METHODS.projectsCreateFromThread]: (wire: Goat2Wire, input: unknown) =>
    createGoat2ProjectFromThread(wire, input as ProjectCreateFromThreadInput),
  [WS_METHODS.projectsWriteFile]: (wire: Goat2Wire, input: unknown) =>
    writeGoat2WorkspaceFile(wire, input as ProjectWriteFileInput),
});
