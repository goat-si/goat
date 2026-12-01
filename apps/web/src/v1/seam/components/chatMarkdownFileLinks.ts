// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chatMarkdownFileLinks.ts @916b5cc.
// Resolves markdown file links against the active workspace via workspace_search_entries using v1's
// pickWorkspaceLinkMatch and workspaceLinkLookupQuery rules.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";
import {
  pickWorkspaceLinkMatch,
  WORKSPACE_BASENAME_LOOKUP_LIMIT,
  workspaceLinkLookupQuery,
} from "@goat/client-runtime/workspace-basename-lookup";
import type {
  EnvironmentId,
  ProjectEntry,
  ProjectId,
  ProjectSearchEntriesInput,
  ProjectSearchEntriesResult,
} from "@goat/contracts";
import * as Cause from "effect/Cause";

import { searchWorkspaceEntries } from "../goat2/files/hostFiles.ts";

const STUB_RUNNER_UNAVAILABLE_MESSAGE = "Not available in GOAT 2 yet.";

export interface ChatFileLinkProject {
  readonly id: ProjectId;
  readonly environmentId: EnvironmentId;
  readonly workspaceRoot: string;
}

export type ChatFileLinkEntrySearcher = (target: {
  readonly environmentId: EnvironmentId;
  readonly input: ProjectSearchEntriesInput;
}) => Promise<AtomCommandResult<ProjectSearchEntriesResult, Error>>;

export interface FindChatFileLinkMatchInput {
  readonly workspaceRelativePath: string;
  readonly cwd: string;
  readonly environmentId: EnvironmentId;
  readonly threadProjectId?: ProjectId | undefined;
  readonly projects?: ReadonlyArray<ChatFileLinkProject> | undefined;
  readonly searchProjectEntries?: ChatFileLinkEntrySearcher | undefined;
  readonly getFilesystemMetadata?: unknown;
}

function isStubRunnerUnavailable(cause: Cause.Cause<Error>): boolean {
  const squashed = Cause.squash(cause);
  return squashed instanceof Error && squashed.message === STUB_RUNNER_UNAVAILABLE_MESSAGE;
}

function resolveSearchCwd(input: FindChatFileLinkMatchInput): string | null {
  const directCwd = input.cwd.trim();
  if (directCwd.length > 0) return directCwd;
  if (input.threadProjectId && input.projects) {
    const project = input.projects.find(
      (candidate) =>
        candidate.environmentId === input.environmentId &&
        candidate.id === input.threadProjectId,
    );
    const root = project?.workspaceRoot.trim();
    if (root && root !== "~") return root;
  }
  return null;
}

async function queryWorkspaceFiles(
  input: FindChatFileLinkMatchInput,
  cwd: string,
  query: string,
): Promise<ReadonlyArray<ProjectEntry> | null> {
  const searchInput: ProjectSearchEntriesInput = {
    cwd,
    query,
    limit: WORKSPACE_BASENAME_LOOKUP_LIMIT,
    kind: "file",
  };

  if (input.searchProjectEntries) {
    try {
      const result = await input.searchProjectEntries({
        environmentId: input.environmentId,
        input: searchInput,
      });
      if (result._tag === "Success") {
        return result.value.entries;
      }
      if (!isStubRunnerUnavailable(result.cause)) {
        return null;
      }
    } catch {
      return null;
    }
  }

  try {
    const result = await searchWorkspaceEntries(searchInput);
    return result.entries;
  } catch {
    return null;
  }
}

export async function findChatFileLinkMatch(
  input: FindChatFileLinkMatchInput,
): Promise<string | null> {
  const cwd = resolveSearchCwd(input);
  if (cwd === null) return null;

  const trimmed = input.workspaceRelativePath.trim();
  if (trimmed.length === 0) return null;

  const normalized = trimmed.replaceAll("\\", "/").replace(/^(?:\.\/)+/, "");
  const query = workspaceLinkLookupQuery(normalized, cwd);
  if (query === null) return null;

  const entries = await queryWorkspaceFiles(input, cwd, query);
  if (entries === null) return null;

  return pickWorkspaceLinkMatch(normalized, cwd, entries);
}
