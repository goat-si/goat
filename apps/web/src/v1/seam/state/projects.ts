// Seam (lane F, then lane P3-F): replaces v1 apps/web/src/state/projects.ts @916b5cc. v1 builds these atoms with
// client-runtime createProjectEnvironmentAtoms (projectCommands.ts:82-200) over its environment RPC; GOAT 2 answers
// them from the host's workspace frames (seam/goat2/files/hostFiles.ts) with v1's inputs, results and errors, so the
// lifted file viewer, projectFilesQueryState and save coordinator run unchanged:
// - readFile (workspace_read_file): read afresh whenever refreshed (v1 staleTimeMs 0); failures are v1
//   ProjectReadFileError with the host's v1 ProjectFileFailure reason.
// - listEntries (workspace_list_entries), optimisticFile (v1's per-file atom of unsaved edits, unchanged).
// - writeFile (workspace_write_file): v1 input (expectedVersion guards against changes on disk), v1 result; also what
//   ProposedPlanCard's "Save to workspace" runs (lane F / Wave 2C), through the timeline's host client if no Files tab
//   installed one. A path that is not workspace-relative fails as v1 workspace_path_outside_root before the host.
// - fileMetadata: v1 reads metadata only for host files outside a workspace (absolute paths); GOAT 2 opens those in a
//   later P3-F slice, so it fails with that reason.
// - searchEntries (workspace_search_entries): live workspace entry search through hostFiles.ts.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import type {
  EnvironmentId,
  ProjectId,
  ProjectListEntriesInput,
  ProjectReadFileInput,
  ProjectSearchEntriesInput,
  ProjectWriteFileInput,
  ProjectWriteFileResult,
} from "@goat/contracts";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";

import {
  listWorkspaceEntries,
  readWorkspaceFile,
  searchWorkspaceEntries,
  writeWorkspaceFile,
} from "../goat2/files/hostFiles.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { readNewThreadDraft, setGoat2HostProjects } from "../goat2/newThreadDraft";
import { currentPalettePort, recordCreatedProjectAlias } from "../goat2/palette/palettePort";

type Target<I> = { readonly environmentId: EnvironmentId; readonly input: I };

const asError = (e: unknown) => (e instanceof Error ? e : new Error(String(e)));

const searchEntriesFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectSearchEntriesInput;
  return Atom.make(Effect.tryPromise({ try: () => searchWorkspaceEntries(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:search-entries:${key}`),
  );
});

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

export const projectEnvironment = {
  searchEntries: (target: Target<ProjectSearchEntriesInput>) => searchEntriesFamily(JSON.stringify(target.input)),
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
  // G20: v1 CommandPalette adds a project by calling projectEnvironment.create -> handleNewThread.
  // Bridges onto GOAT 2's host open_project_folder command via PaletteHostPort.
  create: {
    label: "project:create",
    run: async (_registry, target: Target<{
      readonly projectId: ProjectId;
      readonly title: string;
      readonly workspaceRoot: string;
      readonly createWorkspaceRootIfMissing?: boolean;
      readonly defaultModelSelection?: unknown;
    }>) => {
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Unknown environment.")));
      }
      const port = currentPalettePort();
      if (!port) {
        return AsyncResult.failure(Cause.fail(new Error("Host connection is not available.")));
      }
      const unavailable = port.projectsUnavailable();
      if (unavailable !== null) {
        return AsyncResult.failure(Cause.fail(new Error(`Projects are not available yet: ${unavailable}`)));
      }
      try {
        const opened = await port.openProjectFolder(target.input.workspaceRoot, target.input.createWorkspaceRootIfMissing ? { createIfMissing: true, title: target.input.title } : undefined);
        if ("error" in opened) {
          return AsyncResult.failure(Cause.fail(new Error(opened.error)));
        }
        recordCreatedProjectAlias(target.input.projectId, opened);
        const draft = readNewThreadDraft();
        if (!draft.hostProjects.some((project) => project.id === opened.project.id)) {
          setGoat2HostProjects([...draft.hostProjects, opened.project], draft.projectsUnavailable);
        }
        return AsyncResult.success(undefined);
      } catch (e) {
        return AsyncResult.failure(Cause.fail(asError(e)));
      }
    },
  } satisfies AtomCommand<
    Target<{
      readonly projectId: ProjectId;
      readonly title: string;
      readonly workspaceRoot: string;
      readonly createWorkspaceRootIfMissing?: boolean;
      readonly defaultModelSelection?: unknown;
    }>,
    void,
    Error
  >,
  update: {
    label: "project:update",
    run: async (_registry, _target: Target<unknown>) =>
      AsyncResult.failure(Cause.fail(new Error("Updating projects from the palette is not available yet."))),
  } satisfies AtomCommand<Target<unknown>, void, Error>,
};
