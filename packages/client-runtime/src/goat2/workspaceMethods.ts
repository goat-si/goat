import {
  FilesystemBrowseError,
  ProjectListEntriesError,
  ProjectReadFileError,
  ProjectSearchContentsError,
  ProjectSearchEntriesError,
  WS_METHODS,
  type FilesystemBrowseFailure,
  type FilesystemBrowseInput,
  type FilesystemBrowseResult,
  type ProjectEntriesFailure,
  type ProjectEntry,
  type ProjectFileFailure,
  type ProjectListEntriesInput,
  type ProjectListEntriesResult,
  type ProjectReadFileInput,
  type ProjectReadFileResult,
  type ProjectSearchContentsInput,
  type ProjectSearchContentsResult,
  type ProjectSearchEntriesInput,
  type ProjectSearchEntriesResult,
  type ProjectTextFormat,
} from "@goat2/contracts";
import type {
  ProjectEntry as Goat2ProjectEntry,
  WorkspaceTextFormat,
} from "@goat2/contracts-rs";
import {
  GOAT2_NEW_FOLDER_METHODS,
  createDirectoryFrame,
  directoryCreated,
  workspaceCreateDirectoryFrame,
  workspaceDirectoryCreated,
  type CreateDirectoryInput,
  type WorkspaceCreateDirectoryInput,
} from "@goat2/client/new-folder";
import * as Effect from "effect/Effect";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const KNOWN_ENTRIES_FAILURES: ReadonlySet<string> = new Set<ProjectEntriesFailure>([
  "workspace_root_not_found",
  "workspace_root_create_failed",
  "workspace_root_stat_failed",
  "workspace_root_not_directory",
  "search_index_create_failed",
  "search_index_scan_timed_out",
  "search_index_search_failed",
  "directory_list_failed",
]);

const KNOWN_FILE_FAILURES: ReadonlySet<string> = new Set<ProjectFileFailure>([
  "workspace_path_outside_root",
  "resolved_path_outside_root",
  "path_not_file",
  "binary_file",
  "changed_on_disk",
  "deleted_on_disk",
  "unsupported_text_format",
  "operation_failed",
]);

const KNOWN_BROWSE_FAILURES: ReadonlySet<string> = new Set<FilesystemBrowseFailure>([
  "windows_path_unsupported",
  "current_project_required",
  "read_directory_failed",
]);

function wireDetail(error: unknown, fallback: string): string {
  if (error instanceof Goat2CommandError || error instanceof Goat2WireError) {
    return error.message || fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return error.reason || fallback;
  }
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  return fallback;
}

function mapEntriesFailure(error: unknown, fallback: ProjectEntriesFailure): ProjectEntriesFailure {
  if (error instanceof Goat2CommandError) {
    if (KNOWN_ENTRIES_FAILURES.has(error.reason)) return error.reason as ProjectEntriesFailure;
    if (error.code === "not_found") return "workspace_root_not_found";
  }
  return fallback;
}

function mapFileFailure(error: unknown): ProjectFileFailure {
  if (error instanceof Goat2CommandError) {
    if (KNOWN_FILE_FAILURES.has(error.reason)) return error.reason as ProjectFileFailure;
    if (error.reason === "not_a_file" || error.reason === "is_directory") return "path_not_file";
    if (error.reason === "outside_workspace") return "workspace_path_outside_root";
    if (
      (error.code === "not_found" || error.reason === "not_found") &&
      error.reason !== "thread_not_found"
    ) {
      return "deleted_on_disk";
    }
  }
  return "operation_failed";
}

function mapBrowseFailure(error: unknown): FilesystemBrowseFailure {
  if (error instanceof Goat2CommandError && KNOWN_BROWSE_FAILURES.has(error.reason)) {
    return error.reason as FilesystemBrowseFailure;
  }
  return "read_directory_failed";
}

function mapTextFormat(format: WorkspaceTextFormat | undefined): ProjectTextFormat | undefined {
  if (!format) return undefined;
  const encoding = format.encoding === "utf-8" ? "utf-8" : "unsupported";
  let lineEnding: ProjectTextFormat["lineEnding"] = "lf";
  if (format.lineEnding === "crlf") lineEnding = "crlf";
  else if (format.lineEnding === "cr") lineEnding = "cr";
  else if (format.lineEnding === "mixed") lineEnding = "mixed";
  return { encoding, bom: format.bom, lineEnding };
}

function mapProjectEntry(entry: Goat2ProjectEntry): ProjectEntry {
  return {
    path: entry.path,
    kind: entry.kind === "directory" ? "directory" : "file",
    ...(entry.ignored !== undefined ? { ignored: entry.ignored } : {}),
  };
}

export function listGoat2WorkspaceEntries(
  wire: Wire,
  input: ProjectListEntriesInput & { readonly threadId?: string },
): Effect.Effect<ProjectListEntriesResult, ProjectListEntriesError> {
  return wire
    .command({
      type: "workspace_list_entries",
      ...(input.threadId ? { threadId: input.threadId } : {}),
      cwd: input.cwd,
      directoryPath: input.directoryPath ?? "",
    })
    .pipe(
      Effect.flatMap((value) => {
        const listing = value?.workspaceListing;
        if (!listing) {
          return Effect.fail(
            new ProjectListEntriesError({
              cwd: input.cwd,
              failure: "directory_list_failed",
              detail: "Host did not return a workspace listing",
            }),
          );
        }
        return Effect.succeed<ProjectListEntriesResult>({
          entries: listing.entries.map((entry) => ({
            path: entry.path,
            kind: entry.kind,
            ...(entry.ignored !== undefined ? { ignored: entry.ignored } : {}),
          })),
          truncated: listing.truncated,
        });
      }),
      Effect.mapError((error) =>
        error instanceof ProjectListEntriesError
          ? error
          : new ProjectListEntriesError({
              cwd: input.cwd,
              failure: mapEntriesFailure(error, "directory_list_failed"),
              detail: wireDetail(error, "Failed to list workspace entries"),
              cause: error,
            }),
      ),
    );
}

export function readGoat2WorkspaceFile(
  wire: Wire,
  input: ProjectReadFileInput & { readonly threadId?: string },
): Effect.Effect<ProjectReadFileResult, ProjectReadFileError> {
  return wire
    .command({
      type: "workspace_read_file",
      ...(input.threadId ? { threadId: input.threadId } : {}),
      cwd: input.cwd,
      relativePath: input.relativePath,
      ...(input.allowMissing !== undefined ? { allowMissing: input.allowMissing } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const file = value?.workspaceFile;
        if (!file) {
          return Effect.fail(
            new ProjectReadFileError({
              cwd: input.cwd,
              relativePath: input.relativePath,
              failure: "operation_failed",
            }),
          );
        }
        const textFormat = mapTextFormat(file.textFormat);
        return Effect.succeed<ProjectReadFileResult>({
          relativePath: file.relativePath,
          contents: file.contents,
          byteLength: file.byteLength,
          truncated: file.truncated,
          ...(file.version !== undefined ? { version: file.version } : {}),
          ...(textFormat !== undefined ? { textFormat } : {}),
          ...(file.exists !== undefined ? { exists: file.exists } : {}),
        });
      }),
      Effect.mapError((error) =>
        error instanceof ProjectReadFileError
          ? error
          : new ProjectReadFileError({
              cwd: input.cwd,
              relativePath: input.relativePath,
              failure: mapFileFailure(error),
              ...(error instanceof Goat2CommandError && error.reason === "remote_unsupported" ? { message: error.message } : {}),
              cause: error,
            }),
      ),
    );
}

export function searchGoat2WorkspaceEntries(
  wire: Wire,
  input: ProjectSearchEntriesInput & { readonly threadId?: string },
): Effect.Effect<ProjectSearchEntriesResult, ProjectSearchEntriesError> {
  return wire
    .command({
      type: "workspace_search_entries",
      ...(input.threadId ? { threadId: input.threadId } : {}),
      input: {
        cwd: input.cwd,
        query: input.query,
        limit: input.limit,
        ...(input.kind !== undefined ? { kind: input.kind } : {}),
        ...(input.imageOnly !== undefined ? { imageOnly: input.imageOnly } : {}),
      },
    })
    .pipe(
      Effect.flatMap((value) => {
        const result = value?.workspaceSearchEntries;
        if (!result) {
          return Effect.fail(
            new ProjectSearchEntriesError({
              cwd: input.cwd,
              queryLength: input.query.length,
              limit: input.limit,
              failure: "search_index_search_failed",
              detail: "Host did not return search entries",
            }),
          );
        }
        return Effect.succeed<ProjectSearchEntriesResult>({
          entries: result.entries.map(mapProjectEntry),
          truncated: result.truncated,
        });
      }),
      Effect.mapError((error) =>
        error instanceof ProjectSearchEntriesError
          ? error
          : new ProjectSearchEntriesError({
              cwd: input.cwd,
              queryLength: input.query.length,
              limit: input.limit,
              failure: mapEntriesFailure(error, "search_index_search_failed"),
              detail: wireDetail(error, "Failed to search workspace entries"),
              cause: error,
            }),
      ),
    );
}

export function searchGoat2WorkspaceContents(
  wire: Wire,
  input: ProjectSearchContentsInput & { readonly threadId?: string },
): Effect.Effect<ProjectSearchContentsResult, ProjectSearchContentsError> {
  return wire
    .command({
      type: "workspace_search_contents",
      ...(input.threadId ? { threadId: input.threadId } : {}),
      input: {
        cwd: input.cwd,
        query: input.query,
        limit: input.limit,
        caseSensitive: input.caseSensitive,
        wholeWord: input.wholeWord,
        useRegex: input.useRegex,
      },
    })
    .pipe(
      Effect.flatMap((value) => {
        const result = value?.workspaceSearchContents;
        if (!result) {
          return Effect.fail(
            new ProjectSearchContentsError({
              cwd: input.cwd,
              queryLength: input.query.length,
              limit: input.limit,
              failure: "search_index_search_failed",
              detail: "Host did not return content matches",
            }),
          );
        }
        return Effect.succeed<ProjectSearchContentsResult>({
          matches: result.matches.map((match) => ({
            path: match.path,
            lineNumber: match.lineNumber,
            lineContent: match.lineContent,
            matchRanges: match.matchRanges.map((range) => ({
              start: range.start,
              end: range.end,
            })),
          })),
          truncated: result.truncated,
          ...(result.regexFallbackError !== undefined
            ? { regexFallbackError: result.regexFallbackError }
            : {}),
        });
      }),
      Effect.mapError((error) =>
        error instanceof ProjectSearchContentsError
          ? error
          : new ProjectSearchContentsError({
              cwd: input.cwd,
              queryLength: input.query.length,
              limit: input.limit,
              failure: mapEntriesFailure(error, "search_index_search_failed"),
              detail: wireDetail(error, "Failed to search workspace contents"),
              cause: error,
            }),
      ),
    );
}

export function browseGoat2Directory(
  wire: Wire,
  input: FilesystemBrowseInput,
): Effect.Effect<FilesystemBrowseResult, FilesystemBrowseError> {
  return wire
    .command({
      type: "browse_directory",
      partialPath: input.partialPath,
      ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const result = value?.directoryBrowse;
        if (!result) {
          return Effect.fail(
            new FilesystemBrowseError({
              partialPath: input.partialPath,
              cwd: input.cwd,
              failure: "read_directory_failed",
            }),
          );
        }
        return Effect.succeed<FilesystemBrowseResult>({
          parentPath: result.parentPath,
          entries: result.entries.map((entry) => ({
            name: entry.name,
            fullPath: entry.fullPath,
          })),
        });
      }),
      Effect.mapError((error) =>
        error instanceof FilesystemBrowseError
          ? error
          : new FilesystemBrowseError({
              partialPath: input.partialPath,
              cwd: input.cwd,
              failure: mapBrowseFailure(error),
              ...(error instanceof Goat2CommandError && error.code === "not_found"
                ? { pathMissing: true }
                : {}),
              cause: error,
            }),
      ),
    );
}

export const registerGoat2WorkspaceMethods = () => ({
  [WS_METHODS.projectsListEntries]: (wire: Wire, input: unknown) =>
    listGoat2WorkspaceEntries(wire, input as ProjectListEntriesInput),
  [WS_METHODS.projectsReadFile]: (wire: Wire, input: unknown) =>
    readGoat2WorkspaceFile(wire, input as ProjectReadFileInput),
  [WS_METHODS.projectsSearchEntries]: (wire: Wire, input: unknown) =>
    searchGoat2WorkspaceEntries(wire, input as ProjectSearchEntriesInput),
  [WS_METHODS.projectsSearchContents]: (wire: Wire, input: unknown) =>
    searchGoat2WorkspaceContents(wire, input as ProjectSearchContentsInput),
  [WS_METHODS.filesystemBrowse]: (wire: Wire, input: unknown) =>
    browseGoat2Directory(wire, input as FilesystemBrowseInput),
  [GOAT2_NEW_FOLDER_METHODS.workspaceCreateDirectory]: (wire: Wire, input: unknown) =>
    createGoat2WorkspaceDirectory(wire, input as WorkspaceCreateDirectoryInput),
  [GOAT2_NEW_FOLDER_METHODS.createDirectory]: (wire: Wire, input: unknown) =>
    createGoat2Directory(wire, input as CreateDirectoryInput),
});

/**
 * New folder in a thread's workspace (#5382): `workspace_create_directory`. A refusal passes through as the host's
 * Goat2CommandError (reason invalid_name, already_exists, workspace_path_outside_root, ...).
 */
export function createGoat2WorkspaceDirectory(wire: Wire, input: WorkspaceCreateDirectoryInput) {
  return wire.command(workspaceCreateDirectoryFrame(input)).pipe(
    Effect.flatMap((value) => {
      const made = workspaceDirectoryCreated(value);
      return made ? Effect.succeed(made) : Effect.fail(new Error("Host did not return workspaceDirectoryCreated"));
    }),
  );
}

/** New folder in Add project's browsed folder on the paired host (#5382): `create_directory`, never another machine. */
export function createGoat2Directory(wire: Wire, input: CreateDirectoryInput) {
  return wire.command(createDirectoryFrame(input)).pipe(
    Effect.flatMap((value) => {
      const made = directoryCreated(value);
      return made ? Effect.succeed(made) : Effect.fail(new Error("Host did not return directoryCreated"));
    }),
  );
}
