import { useAtomRefresh, useAtomValue } from "@effect/atom-react";
import {
  type EnvironmentId,
  type ProjectListEntriesResult,
  ProjectReadFileError,
  type ProjectReadFileResult,
  type ProjectWriteFileResult,
  GOAT_PROJECT_FILE_NAME,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom } from "effect/reactivity";

import { appAtomRegistry } from "~/rpc/atomRegistry";
import { useFilesystemReadAccess } from "~/state/filesystem";
import { projectEnvironment } from "~/state/projects";
import { useProjectPathSearch } from "~/state/queries";
import { executeAtomQuery } from "~/lib/atomCommands.ts";
import { revisionedQuery } from "~/state/revisionedQuery";

import { useTimelineThreadId } from "~/state/queries";

import { FileSaveSession } from "./fileSaveCoordinator";
import "../../i18n/groups/mediaView.ts";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

const EMPTY_PROJECT_FILE_PATH = "";
const EMPTY_PROJECT_ENTRIES_QUERY_ATOM = Atom.make(
  AsyncResult.initial<ProjectListEntriesResult, never>(false),
);
const EMPTY_PROJECT_FILE_QUERY_ATOM = Atom.make(
  AsyncResult.initial<ProjectReadFileResult, never>(false),
).pipe(Atom.withLabel("project-file-query:empty"));
export function optimisticFileAtom(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
) {
  return projectEnvironment.optimisticFile({ environmentId, cwd, relativePath, ...(threadId ? { threadId } : {}) });
}

const fileSaveSessions = new WeakMap<ReturnType<typeof optimisticFileAtom>, FileSaveSession>();

export function getProjectFileSaveSession(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
): FileSaveSession {
  const atom = optimisticFileAtom(environmentId, cwd, relativePath, threadId);
  let session = fileSaveSessions.get(atom);
  if (!session) {
    session = new FileSaveSession();
    fileSaveSessions.set(atom, session);
  }
  return session;
}

// Dirty contents must survive a closed preview, including failed or unauthorized saves.
const unsavedFileMounts = new Map<ReturnType<typeof optimisticFileAtom>, () => void>();

function releaseUnsavedFile(atom: ReturnType<typeof optimisticFileAtom>): void {
  const unmount = unsavedFileMounts.get(atom);
  unsavedFileMounts.delete(atom);
  unmount?.();
}

interface ProjectQueryState<A> {
  readonly data: A | null;
  readonly error: string | null;
  readonly isPending: boolean;
  readonly refresh: () => void;
}

interface ProjectFileQueryState extends ProjectQueryState<ProjectReadFileResult> {
  readonly readError: ProjectReadFileError | null;
  readonly isNotFile: boolean;
  readonly isFile: boolean;
}

function getProjectEntriesQueryAtom(
  environmentId: EnvironmentId,
  cwd: string,
  directoryPath?: string,
  threadId?: string | null,
) {
  return projectEnvironment.listEntries({
    environmentId,
    input: { cwd, ...(threadId ? { threadId } : {}), ...(directoryPath !== undefined ? { directoryPath } : {}) },
  });
}

export function getProjectFileQueryAtom(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string | null,
  threadId?: string | null,
) {
  return projectEnvironment.readFile({
    environmentId,
    input: {
      cwd,
      relativePath: relativePath ?? EMPTY_PROJECT_FILE_PATH,
      ...(threadId ? { threadId } : {}),
      ...(relativePath === GOAT_PROJECT_FILE_NAME ? { allowMissing: true } : {}),
    },
  });
}

export function setProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  contents: string,
  threadId?: string | null,
): void {
  const atom = optimisticFileAtom(environmentId, cwd, relativePath, threadId);
  if (!unsavedFileMounts.has(atom)) {
    unsavedFileMounts.set(atom, appAtomRegistry.mount(atom));
  }
  const baseline =
    appAtomRegistry.get(atom)?.data ?? getProjectFileData(environmentId, cwd, relativePath, threadId);
  appAtomRegistry.set(atom, {
    confirmedAgainst: undefined,
    data: {
      ...baseline,
      relativePath,
      contents,
      byteLength: new TextEncoder().encode(contents).byteLength,
      truncated: false,
    },
  });
}

export function getOptimisticProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
): ProjectReadFileResult | null {
  return appAtomRegistry.get(optimisticFileAtom(environmentId, cwd, relativePath, threadId))?.data ?? null;
}

/** Retain the version that produced a dirty buffer, even when the query refreshes. */
export function getProjectFileData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
) {
  const optimistic = getOptimisticProjectFileQueryData(environmentId, cwd, relativePath, threadId);
  if (optimistic) return optimistic;
  return Option.getOrNull(
    AsyncResult.value(
      appAtomRegistry.get(getProjectFileQueryAtom(environmentId, cwd, relativePath, threadId)),
    ),
  );
}

export async function reloadProjectFileData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
) {
  const query = getProjectFileQueryAtom(environmentId, cwd, relativePath, threadId);
  appAtomRegistry.refresh(query);
  const result = await executeAtomQuery(appAtomRegistry, query, {
    reportDefect: false,
    reportFailure: false,
  });
  if (result._tag === "Success") {
    clearProjectFileQueryData(environmentId, cwd, relativePath, threadId);
    getProjectFileSaveSession(environmentId, cwd, relativePath, threadId).discard();
  }
  return result;
}

export function getProjectFileContents(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
): string | undefined {
  const optimistic = getOptimisticProjectFileQueryData(environmentId, cwd, relativePath, threadId);
  if (optimistic) return optimistic.contents;
  const result = appAtomRegistry.get(getProjectFileQueryAtom(environmentId, cwd, relativePath, threadId));
  const data = Option.getOrUndefined(AsyncResult.value(result));
  return data?.exists === false ? undefined : data?.contents;
}

export function getUnsavedProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
): ProjectReadFileResult | null {
  const optimistic = appAtomRegistry.get(optimisticFileAtom(environmentId, cwd, relativePath, threadId));
  return optimistic?.confirmedAgainst === undefined ? (optimistic?.data ?? null) : null;
}

export function confirmProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  contents: string,
  written?: ProjectWriteFileResult,
  threadId?: string | null,
): boolean {
  const atom = optimisticFileAtom(environmentId, cwd, relativePath, threadId);
  let optimisticFile = appAtomRegistry.get(atom);
  if (optimisticFile && written?.version !== undefined) {
    optimisticFile = {
      ...optimisticFile,
      data: { ...optimisticFile.data, version: written.version },
    };
    appAtomRegistry.set(atom, optimisticFile);
  }
  if (optimisticFile?.data.contents !== contents) return false;

  const queryAtom = getProjectFileQueryAtom(environmentId, cwd, relativePath, threadId);
  const confirmed = {
    ...optimisticFile,
    confirmedAgainst: appAtomRegistry.get(queryAtom),
  };
  appAtomRegistry.set(atom, confirmed);
  releaseUnsavedFile(atom);
  appAtomRegistry.refresh(queryAtom);
  void executeAtomQuery(appAtomRegistry, queryAtom, {
    reportDefect: false,
    reportFailure: false,
  }).then((result) => {
    if (result._tag === "Success" && appAtomRegistry.get(atom) === confirmed) {
      appAtomRegistry.set(atom, null);
    }
  });
  return true;
}

export function resolveProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string | null,
  data: ProjectReadFileResult | null,
  threadId?: string | null,
): ProjectReadFileResult | null {
  if (relativePath === null) return data;
  return appAtomRegistry.get(optimisticFileAtom(environmentId, cwd, relativePath, threadId))?.data ?? data;
}

export function clearProjectFileQueryData(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  threadId?: string | null,
): void {
  const atom = optimisticFileAtom(environmentId, cwd, relativePath, threadId);
  appAtomRegistry.set(atom, null);
  releaseUnsavedFile(atom);
}

function failureCause<A>(result: AsyncResult.AsyncResult<A, unknown>): unknown {
  return result._tag === "Failure" ? Cause.squash(result.cause) : null;
}

function errorMessage(cause: unknown, t: ReturnType<typeof useWebT>): string | null {
  if (cause === null) return null;
  return cause instanceof Error ? cause.message : t("fileView.preview.queryFailed");
}

const isProjectReadFileError = Schema.is(ProjectReadFileError);

/** `revision` is the workspace mutation id; a new one refetches the listing. */
export function useProjectEntriesQuery(
  environmentId: EnvironmentId,
  cwd: string,
  directoryPath?: string,
  revision?: string | null,
): ProjectQueryState<ProjectListEntriesResult> {
  const t = useWebT();
  const threadId = useTimelineThreadId();
  const fileAccess = useFilesystemReadAccess(environmentId);
  const { canReadFiles } = fileAccess;
  const atom = canReadFiles
    ? getProjectEntriesQueryAtom(environmentId, cwd, directoryPath, threadId)
    : EMPTY_PROJECT_ENTRIES_QUERY_ATOM;
  const result = useAtomValue(revisionedQuery(atom, canReadFiles ? revision : undefined));
  const refreshAtom = useAtomRefresh(atom);
  const refresh = () => refreshAtom();
  return {
    data: Option.getOrNull(AsyncResult.value(result)),
    error: fileAccess.isPending
      ? null
      : canReadFiles
        ? errorMessage(failureCause(result), t)
        : (fileAccess.error ?? t("mediaView.access.denied")),
    isPending: fileAccess.isPending || result.waiting,
    refresh,
  };
}

/** Empty queries return frecency-ranked files without transferring the full workspace listing. */
export function useProjectFilePickerQuery(
  environmentId: EnvironmentId,
  cwd: string,
  query: string,
  limit: number,
  options?: { readonly imageOnly?: boolean; readonly includeDirectories?: boolean },
) {
  const search = useProjectPathSearch(
    {
      environmentId,
      cwd,
      query,
      ...(options?.includeDirectories && query.trim() ? {} : { kind: "file" as const }),
      ...(options?.imageOnly ? { imageOnly: true } : {}),
    },
    limit,
    { allowEmptyQuery: true },
  );

  return {
    entries: search.isPending ? [] : search.entries,
    error: search.error,
    isPending: search.isPending,
    matchedQuery: search.searchedQuery,
  };
}

export function useProjectFileQuery(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string | null,
  enabled = true,
): ProjectFileQueryState {
  const t = useWebT();
  const threadId = useTimelineThreadId();
  // Read media-like paths too; a failed read is how folders with those names are detected.
  const fileAccess = useFilesystemReadAccess(environmentId);
  const { canReadFiles } = fileAccess;
  const isQueryEnabled = enabled;
  const atom =
    enabled && canReadFiles
      ? getProjectFileQueryAtom(environmentId, cwd, relativePath, threadId)
      : EMPTY_PROJECT_FILE_QUERY_ATOM;
  const result = useAtomValue(atom);
  const refreshAtom = useAtomRefresh(atom);
  const refresh = () => refreshAtom();
  const readData = Option.getOrNull(AsyncResult.value(result));
  const isMissing = readData?.exists === false;
  const optimisticResult = useAtomValue(
    optimisticFileAtom(environmentId, cwd, relativePath ?? EMPTY_PROJECT_FILE_PATH, threadId),
  );
  const optimisticFile = relativePath === null ? null : optimisticResult;
  const cause = failureCause(result);
  const readError = isProjectReadFileError(cause) ? cause : null;
  const data = canReadFiles ? (optimisticFile?.data ?? (isMissing ? null : readData)) : null;
  const isNotFile = readError?.failure === "path_not_file";

  return {
    data,
    error:
      !isQueryEnabled || fileAccess.isPending
        ? null
        : canReadFiles
          ? isMissing && !optimisticFile
            ? t("fileView.missing.notFound", { path: relativePath ?? "" })
            : errorMessage(cause, t)
          : (fileAccess.error ?? t("mediaView.access.denied")),
    isPending: isQueryEnabled && (fileAccess.isPending || result.waiting),
    readError,
    isNotFile,
    // A folder error overrides cached contents retained across failed refreshes.
    isFile: !isNotFile && (data !== null || readError?.failure === "binary_file"),
    refresh,
  };
}
