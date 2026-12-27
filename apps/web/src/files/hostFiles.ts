import { webT } from "../i18n/index";
// GOAT 2 Files tab (lane P3-F): the host calls behind v1's project file atoms (seam/state/projects.ts) and asset URLs
// (seam/state/assets.ts). The mounted Files surface installs its host client here; every call answers v1's result
// shape or fails with v1's error (ProjectReadFileError / ProjectWriteFileError carrying the host's v1
// ProjectFileFailure reason), so the lifted viewer, query state and save coordinator run unchanged.
import {
  type ProjectFileFailure,
  type ProjectListEntriesResult,
  ProjectReadFileError,
  type ProjectReadFileResult,
  type ProjectSearchContentsInput,
  type ProjectSearchContentsResult,
  type ProjectSearchEntriesInput,
  type ProjectSearchEntriesResult,
  ProjectWriteFileError,
  type ProjectWriteFileResult,
} from "@goat2/contracts";

import { findThreadCard } from "../host/threadIdentity.ts";
import type { HostClient } from "../host/client.ts";
import type { WorkspaceFileScope } from "@goat2/client";
import { appAtomRegistry } from "../rpc/atomRegistry";
import {
  getWorkspaceMutationRevision,
  notifyWorkspaceMutation,
  subscribeWorkspaceMutation,
  useWorkspaceMutationRevision,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
} from "../forge/forgePort.ts";
import { timelineHostAtom } from "../timeline/hostItems.ts";
import { newFolderErrorMessage } from "./newFolderErrors.ts";
import type { ProjectTextFormat } from "@goat2/contracts";

export {
  getWorkspaceMutationRevision,
  notifyWorkspaceMutation,
  subscribeWorkspaceMutation,
  useWorkspaceMutationRevision,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
};

let filesClient: HostClient | null = null;

/** The host client file reads, saves and asset URLs go through (null: no Files tab mounted). */
export function setGoat2FilesClient(client: HostClient | null): void {
  filesClient = client;
}

// v1 names a viewer's images and PDFs by thread and path (AssetResource "media-file"); the mounted Files tab says
// which folder each thread's paths are in.
const threadFolders = new Map<string, string>();
/** The Files tab of `threadId` shows `cwd`; the returned function forgets it (on unmount). */
export function registerFilesThread(threadId: string, cwd: string): () => void {
  threadFolders.set(threadId, cwd);
  return () => {
    if (threadFolders.get(threadId) === cwd) threadFolders.delete(threadId);
  };
}
export function filesThreadFolder(threadId: string): string | null {
  return threadFolders.get(threadId) ?? null;
}

const FAILURES = new Set<string>([
  "workspace_path_outside_root",
  "resolved_path_outside_root",
  "path_not_file",
  "binary_file",
  "changed_on_disk",
  "deleted_on_disk",
  "unsupported_text_format",
  "operation_failed",
]);

type HostError = { readonly code?: string; readonly reason?: string; readonly message?: string } | undefined;
const failureOf = (error: HostError): ProjectFileFailure => {
  if (error?.reason && FAILURES.has(error.reason)) return error.reason as ProjectFileFailure;
  if (error?.reason === "not_a_file" || error?.reason === "is_directory") return "path_not_file";
  if (error?.reason === "outside_workspace" || error?.reason === "sensitive_path_blocked") {
    return "workspace_path_outside_root";
  }
  if (
    (error?.code === "not_found" || error?.reason === "not_found") &&
    error?.reason !== "thread_not_found"
  ) {
    return "deleted_on_disk";
  }
  return "operation_failed";
};

const FILE_ERROR_CODES = new Set(["not_found", "permission_denied", "payload_too_large"]);
const FILE_ERROR_REASONS = new Set([
  "not_found",
  "permission_denied",
  "not_authorized",
  "not_allowed",
  "payload_too_large",
  "too_large",
  "not_a_file",
  "is_directory",
  "outside_workspace",
  "sensitive_path_blocked",
]);

function connected(): HostClient {
  // A Files tab installs its client; without one (a timeline plan's "Save to workspace") the timeline's client serves.
  const client = filesClient ?? appAtomRegistry.get(timelineHostAtom);
  if (client === null) throw new Error(webT("common.machinesNotConnected"));
  return client;
}

export async function readWorkspaceFile(input: {
  readonly cwd: string;
  readonly relativePath: string;
  readonly allowMissing?: boolean | undefined;
} & WorkspaceFileScope): Promise<ProjectReadFileResult> {
  const answer = await connected().workspaceReadFile({
    cwd: input.cwd,
    relativePath: input.relativePath,
    ...(input.threadId ? { threadId: input.threadId } : {}),
    ...(input.machine ? { machine: input.machine } : {}),
    ...(input.allowMissing ? { allowMissing: true } : {}),
  } as Parameters<HostClient["workspaceReadFile"]>[0]);
  const file = answer.ok ? answer.value?.workspaceFile : undefined;
  if (!file) {
    const isMappedFileError =
      (answer.error?.reason && (FAILURES.has(answer.error.reason) || FILE_ERROR_REASONS.has(answer.error.reason))) ||
      (answer.error?.code && FILE_ERROR_CODES.has(answer.error.code) && answer.error?.reason !== "thread_not_found");
    if (answer.error?.reason && !isMappedFileError && answer.error.message) {
      throw new Error(answer.error.message);
    }
    throw new ProjectReadFileError({
      cwd: input.cwd,
      relativePath: input.relativePath,
      failure: failureOf(answer.error),
      ...(answer.error ? { cause: answer.error } : {}),
    });
  }
  const { offset: _offset, nextOffset: _nextOffset, ...result } = file as typeof file & {
    offset?: number;
    nextOffset?: number;
  };
  return result as unknown as ProjectReadFileResult;
}

function isWorkspaceRelative(path: string): boolean {
  const trimmed = path.trim();
  if (!trimmed || trimmed.startsWith("/") || trimmed.startsWith("\\") || trimmed.startsWith("~")) return false;
  if (/^[a-zA-Z]:/.test(trimmed)) return false;
  // A ".." segment leaves the workspace. Win32 also drops trailing dots and spaces from each segment, so a segment of
  // only dots and spaces with two or more dots (".. ", ". .", "...") can reach the parent there too.
  return !trimmed.split(/[\\/]/).some((segment) => /^[. ]+$/.test(segment) && (segment.match(/\./g)?.length ?? 0) >= 2);
}

export async function writeWorkspaceFile(input: {
  readonly threadId: string;
  readonly machine?: { readonly nodeId: string; readonly name: string };
  readonly cwd: string;
  readonly relativePath: string;
  readonly contents: string;
  readonly expectedVersion?: string;
  readonly textFormat?: ProjectTextFormat;
} & WorkspaceFileScope): Promise<ProjectWriteFileResult> {
  // v1: only a workspace-relative path is writable (the host refuses the rest too; this keeps an agent-written plan
  // path such as "../x.md" or "/etc/x" from reaching it). Names with "#", "%" or "?" stay valid file names.
  if (!isWorkspaceRelative(input.relativePath)) {
    throw new ProjectWriteFileError({
      cwd: input.cwd,
      relativePath: input.relativePath,
      failure: "workspace_path_outside_root",
    });
  }
  const client = connected();
  const answer = await client.workspaceWriteFile(input);
  const written = answer.ok ? answer.value?.workspaceFileWritten : undefined;
  if (!written) {
    if (answer.error?.reason && !FAILURES.has(answer.error.reason) && answer.error.message) {
      throw new Error(answer.error.message);
    }
    throw new ProjectWriteFileError({
      cwd: input.cwd,
      relativePath: input.relativePath,
      failure: failureOf(answer.error),
    });
  }
  const machineNodeId =
    input.machine?.nodeId ??
    (input.threadId ? findThreadCard(client.getSnapshot().state.cards, input.threadId)?.machine?.nodeId : undefined);
  notifyWorkspaceMutation(input.cwd, machineNodeId);
  return written as unknown as ProjectWriteFileResult;
}

/** The Files tree's New folder: a folder (`a/b` nests) in the thread's workspace, on the machine that runs the thread. */
export async function createWorkspaceFolder(input: {
  readonly threadId: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | undefined;
  readonly cwd: string;
  readonly relativePath: string;
}): Promise<{ readonly relativePath: string } | { readonly error: string }> {
  const client = connected();
  const answer = await client.command({
    type: "workspace_create_directory",
    cwd: input.cwd,
    threadId: input.threadId,
    relativePath: input.relativePath,
    ...(input.machine ? { machine: input.machine } : {}),
  });
  const made = answer.ok ? answer.value?.workspaceDirectoryCreated : undefined;
  if (!made) return { error: newFolderErrorMessage(answer.error) };
  const machineNodeId =
    input.machine?.nodeId ?? findThreadCard(client.getSnapshot().state.cards, input.threadId)?.machine?.nodeId;
  notifyWorkspaceMutation(input.cwd, machineNodeId);
  return { relativePath: made.relativePath };
}

export async function listWorkspaceEntries(input: {
  readonly cwd: string;
  readonly directoryPath?: string | undefined;
} & WorkspaceFileScope): Promise<ProjectListEntriesResult> {
  const answer = await connected().workspaceListEntries(input.cwd, input.directoryPath ?? "", input.threadId || input.machine ? { ...(input.threadId ? { threadId: input.threadId } : {}), ...(input.machine ? { machine: input.machine } : {}) } : undefined);
  const listing = answer.ok ? answer.value?.workspaceListing : undefined;
  if (!listing) throw new Error(answer.error?.message ?? webT("files.listFolderFailed"));
  return listing as unknown as ProjectListEntriesResult;
}

export async function searchWorkspaceEntries(
  input: ProjectSearchEntriesInput & WorkspaceFileScope,
  clientOverride?: HostClient | null,
): Promise<ProjectSearchEntriesResult> {
  const client = clientOverride ?? connected();
  const wireInput: Parameters<HostClient["workspaceSearchEntries"]>[0] = {
    cwd: input.cwd,
    query: input.query,
    limit: input.limit,
    ...(input.kind !== undefined ? { kind: input.kind } : {}),
    ...(input.imageOnly !== undefined ? { imageOnly: input.imageOnly } : {}),
  };
  const scope = input.threadId || input.machine ? { ...(input.threadId ? { threadId: input.threadId } : {}), ...(input.machine ? { machine: input.machine } : {}) } : undefined;
  const answer = scope ? await client.workspaceSearchEntries(wireInput, scope) : await client.workspaceSearchEntries(wireInput);
  const found = answer.ok ? answer.value?.workspaceSearchEntries : undefined;
  if (!found) {
    throw new Error(answer.error?.message ?? webT("files.searchFailed"));
  }
  return found as unknown as ProjectSearchEntriesResult;
}

export async function searchWorkspaceContents(
  input: ProjectSearchContentsInput & WorkspaceFileScope,
  clientOverride?: HostClient | null,
): Promise<ProjectSearchContentsResult> {
  const client = clientOverride ?? connected();
  const wireInput: Parameters<HostClient["workspaceSearchContents"]>[0] = {
    cwd: input.cwd,
    query: input.query,
    limit: input.limit,
    caseSensitive: input.caseSensitive,
    wholeWord: input.wholeWord,
    useRegex: input.useRegex,
  };
  const scope = input.threadId || input.machine ? { ...(input.threadId ? { threadId: input.threadId } : {}), ...(input.machine ? { machine: input.machine } : {}) } : undefined;
  const answer = scope ? await client.workspaceSearchContents(wireInput, scope) : await client.workspaceSearchContents(wireInput);
  const found = answer.ok ? answer.value?.workspaceSearchContents : undefined;
  if (!found) {
    throw new Error(answer.error?.message ?? webT("search.contentsFailed"));
  }
  return found as unknown as ProjectSearchContentsResult;
}

/** A host URL for a workspace file (images, PDF, media, large-file pages), relative to the host's origin. */
export async function workspaceAssetUrl(
  cwd: string,
  relativePath: string,
  scope?: WorkspaceFileScope,
): Promise<{
  readonly relativeUrl: string;
  readonly expiresAt: number;
}> {
  const answer = await connected().workspaceAssetUrl(cwd, relativePath, scope);
  const url = answer.ok ? answer.value?.assetUrl : undefined;
  if (!url) throw new Error(answer.error?.message ?? webT("files.showFileFailed"));
  return url as { relativeUrl: string; expiresAt: number };
}
