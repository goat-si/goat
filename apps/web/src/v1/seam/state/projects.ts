// Seam (lane F, then lane P3-F): replaces v1 apps/web/src/state/projects.ts @916b5cc. v1 builds these atoms with
// client-runtime createProjectEnvironmentAtoms (projectCommands.ts:82-200) over its environment RPC; GOAT 2 answers
// them from the host's workspace frames (seam/goat2/files/hostFiles.ts) with v1's inputs, results and errors, so the
// lifted file viewer, projectFilesQueryState and save coordinator run unchanged:
// - readFile (workspace_read_file): read afresh whenever refreshed (v1 staleTimeMs 0); failures are v1
//   ProjectReadFileError with the host's v1 ProjectFileFailure reason.
// - listEntries (workspace_list_entries), optimisticFile (v1's per-file atom of unsaved edits, unchanged).
// - writeFile (workspace_write_file): v1 input (expectedVersion guards against changes on disk), v1 result; also what
//   ProposedPlanCard's "Save to workspace" runs (lane F / Wave 2C), through the timeline's host client if no Files tab
//   installed one.
// - fileMetadata: v1 reads metadata only for host files outside a workspace (absolute paths); GOAT 2 opens those in a
//   later P3-F slice, so it fails with that reason.
// - searchEntries (lane F, ChatMarkdown file links): GOAT 2 has no web workspace search yet, so it fails.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type { EnvironmentId, ProjectListEntriesInput, ProjectReadFileInput, ProjectWriteFileInput, ProjectWriteFileResult } from "@goat/contracts";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";

import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { resolveSafeWorkspaceRelativePath } from "../goat2/timeline/assetUrl.ts";
import { timelineHostAtom } from "../goat2/timeline/hostItems.ts";
import { listWorkspaceEntries, readWorkspaceFile, writeWorkspaceFile } from "../goat2/files/hostFiles.ts";

type Target<I> = { readonly environmentId: EnvironmentId; readonly input: I };

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const searchEntries = Atom.family((_target: any) => Atom.make(AsyncResult.failure<any, Error>(Cause.fail(new Error("GOAT 2 has no workspace search yet.")))));

const asError = (e: unknown) => (e instanceof Error ? e : new Error(String(e)));

const readFileFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectReadFileInput;
  return Atom.make(Effect.tryPromise({ try: () => readWorkspaceFile(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:read-file:${key}`),
  );
});
const listEntriesFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectListEntriesInput;
  return Atom.make(Effect.tryPromise({ try: () => listWorkspaceEntries(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:list-entries:${key}`),
  );
});

/** v1 OptimisticProjectFile (projectCommands.ts:46-49): a file's unsaved contents over its last read. */
export interface OptimisticProjectFile {
  readonly data: import("@goat/contracts").ProjectReadFileResult;
  readonly confirmedAgainst: object | null | undefined;
}
const optimisticFileFamily = Atom.family((_key: string) => Atom.make<OptimisticProjectFile | null>(null));

const hostFilesNotYet = Atom.make(
  AsyncResult.failure<{ readonly kind: "file" | "directory" }, Error>(
    Cause.fail(new Error("Files outside the workspace open in a later version.")),
  ),
);

// Wave 2C ("Save to workspace" from a timeline plan, uxClosures.test.tsx): a checked save through the timeline's host
// client. projectEnvironment.writeFile below is the typed v1 command the file viewer's save coordinator needs (version,
// textFormat, v1 ProjectWriteFileError reasons); it reaches the timeline's client too when no Files tab is open.
export interface WriteWorkspaceFileInput {
  readonly environmentId?: string;
  readonly input?: {
    readonly cwd?: string;
    readonly relativePath?: string;
    readonly contents?: string;
    readonly expectedVersion?: string;
  };
}

export async function runWriteWorkspaceFile(
  raw: WriteWorkspaceFileInput,
): Promise<AtomCommandResult<{ readonly relativePath: string }, Error>> {
  const client = appAtomRegistry.get(timelineHostAtom);
  if (!client) {
    return AsyncResult.failure(Cause.fail(new Error("Not connected to the host.")));
  }
  const cwd = raw?.input?.cwd?.trim() ?? "";
  const requestedPath = raw?.input?.relativePath?.trim() ?? "";
  const contents = raw?.input?.contents;
  if (!cwd) {
    return AsyncResult.failure(Cause.fail(new Error("Workspace path is unavailable.")));
  }
  const safePath = resolveSafeWorkspaceRelativePath(requestedPath, cwd);
  if (!safePath) {
    return AsyncResult.failure(
      Cause.fail(new Error("Invalid workspace path. Use a relative path inside the workspace.")),
    );
  }
  if (typeof contents !== "string") {
    return AsyncResult.failure(Cause.fail(new Error("File contents are missing.")));
  }
  const result = await client.command({
    type: "workspace_write_file",
    cwd,
    relativePath: safePath,
    contents,
    ...(raw?.input?.expectedVersion ? { expectedVersion: raw.input.expectedVersion } : {}),
  });
  if (!result.ok) {
    return AsyncResult.failure(
      Cause.fail(new Error(result.error?.message ?? "Could not save file to workspace.")),
    );
  }
  const savedPath = result.value?.workspaceFileWritten?.relativePath ?? safePath;
  return AsyncResult.success({ relativePath: savedPath });
}

export const projectEnvironment = {
  searchEntries,
  readFile: (target: Target<ProjectReadFileInput>) => readFileFamily(JSON.stringify(target.input)),
  listEntries: (target: Target<ProjectListEntriesInput>) => listEntriesFamily(JSON.stringify(target.input)),
  optimisticFile: (target: { readonly environmentId: EnvironmentId; readonly cwd: string; readonly relativePath: string }) =>
    optimisticFileFamily(JSON.stringify([target.environmentId, target.cwd, target.relativePath])),
  fileMetadata: (_target: Target<{ readonly path: string }>) => hostFilesNotYet,
  writeFile: {
    label: "project:write-file",
    run: async (_registry, target) => {
      try {
        return AsyncResult.success(await writeWorkspaceFile(target.input));
      } catch (e) {
        return AsyncResult.failure(Cause.fail(asError(e)));
      }
    },
  } satisfies AtomCommand<Target<ProjectWriteFileInput>, ProjectWriteFileResult, Error>,
};
