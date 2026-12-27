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
  ProjectIconOverride,
  ProjectId,
  ProjectListEntriesInput,
  ProjectReadFileInput,
  ProjectSearchEntriesInput,
  ProjectWriteFileInput,
  ProjectWriteFileResult,
} from "@goat2/contracts";
import type { AtomCommand, AtomCommandResult } from "~/lib/atomCommands.ts";
import type { ClientFrame } from "@goat2/contracts-rs";

import type { HostClient } from "../host/client.ts";
import type { WorkspaceFileScope } from "@goat2/client";
import { appAtomRegistry } from "../rpc/atomRegistry";
import {
  listWorkspaceEntries,
  readWorkspaceFile,
  searchWorkspaceEntries,
  writeWorkspaceFile,
} from "../files/hostFiles.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { addRemoteNewThreadProject, readLocalHostProjects, readNewThreadDraft, setGoat2HostProjects } from "../newThreadDraft";
import { projectTitles, readMachineProjects, setMachineProjects } from "../newThreadMachines";
import { addProjectMachineFor } from "../palette/addProjectTarget";
import { currentPalettePort, recordCreatedProjectAlias } from "../palette/palettePort";
import { markMachineDispatchHighlight } from "../fleet/dispatchToMachine.ts";
import { toastManager } from "../components/ui/toast";
import { webT } from "../i18n/index.ts";
import { timelineHostAtom } from "../timeline/hostItems.ts";

type Target<I> = { readonly environmentId: EnvironmentId; readonly input: I & WorkspaceFileScope };

export interface ProjectUpdateInput {
  readonly projectId: ProjectId | string;
  readonly title?: string;
  readonly workspaceRoot?: string;
  readonly faviconPath?: string | null;
  readonly projectIcon?: ProjectIconOverride | null;
  readonly pinned?: boolean;
  readonly archived?: boolean;
}

type UpdateProjectFrame = Extract<ClientFrame, { readonly type: "update_project" }>;

/** Sends `update_project` to the live GOAT 2 host and syncs the updated project into `newThreadDraft`. */
export async function updateProjectOnHost(
  client: Pick<HostClient, "command" | "getSnapshot">,
  input: ProjectUpdateInput,
): Promise<AtomCommandResult<void, Error>> {
  if (client.getSnapshot().connection !== "open") {
    return AsyncResult.failure(Cause.fail(new Error(webT("thread.action.notConnected"))));
  }
  const frame: Omit<UpdateProjectFrame, "reqId" | "clientRequestId"> = {
    type: "update_project",
    projectId: String(input.projectId),
    ...(input.title !== undefined ? { title: input.title } : {}),
    ...(input.workspaceRoot !== undefined ? { workspaceRoot: input.workspaceRoot } : {}),
    ...(input.faviconPath !== undefined ? { faviconPath: input.faviconPath } : {}),
    ...(input.projectIcon !== undefined
      ? { projectIcon: input.projectIcon as Exclude<UpdateProjectFrame["projectIcon"], undefined> }
      : {}),
    ...(input.pinned !== undefined ? { pinned: input.pinned } : {}),
    ...(input.archived !== undefined ? { archived: input.archived } : {}),
  };
  try {
    const result = await client.command(frame);
    if (!result.ok) {
      return AsyncResult.failure(
        Cause.fail(new Error(result.error?.message ?? webT("appError.projectUpdateFailed"))),
      );
    }
    const updated = result.value?.project;
    if (updated) {
      const local = readLocalHostProjects();
      const exists = local.projects.some((project) => project.id === updated.id);
      const nextProjects = exists
        ? local.projects.map((project) => (project.id === updated.id ? updated : project))
        : [...local.projects, updated];
      setGoat2HostProjects(nextProjects, local.unavailable);
    }
    return AsyncResult.success(undefined);
  } catch (e) {
    return AsyncResult.failure(Cause.fail(asError(e)));
  }
}

const asError = (e: unknown) => (e instanceof Error ? e : new Error(String(e)));

const searchEntriesFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectSearchEntriesInput & WorkspaceFileScope;
  return Atom.make(Effect.tryPromise({ try: () => searchWorkspaceEntries(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:search-entries:${key}`),
  );
});

const readFileFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectReadFileInput & WorkspaceFileScope;
  return Atom.make(Effect.tryPromise({ try: () => readWorkspaceFile(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:read-file:${key}`),
  );
});
const listEntriesFamily = Atom.family((key: string) => {
  const input = JSON.parse(key) as ProjectListEntriesInput & WorkspaceFileScope;
  return Atom.make(Effect.tryPromise({ try: () => listWorkspaceEntries(input), catch: asError })).pipe(
    Atom.withLabel(`goat2:projects:list-entries:${key}`),
  );
});

/** v1 OptimisticProjectFile (projectCommands.ts:46-49): a file's unsaved contents over its last read. */
export interface OptimisticProjectFile {
  readonly data: import("@goat2/contracts").ProjectReadFileResult;
  readonly confirmedAgainst: object | null | undefined;
}
const optimisticFileFamily = Atom.family((_key: string) => Atom.make<OptimisticProjectFile | null>(null));

const hostFilesNotYet = Atom.make(() =>
  AsyncResult.failure<{ readonly kind: "file" | "directory" }, Error>(
    Cause.fail(new Error(webT("appError.outsideFiles"))),
  ),
);

export const projectEnvironment = {
  searchEntries: (target: Target<ProjectSearchEntriesInput>) => searchEntriesFamily(JSON.stringify(target.input)),
  readFile: (target: Target<ProjectReadFileInput>) => readFileFamily(JSON.stringify(target.input)),
  listEntries: (target: Target<ProjectListEntriesInput>) => listEntriesFamily(JSON.stringify(target.input)),
  optimisticFile: (target: { readonly environmentId: EnvironmentId; readonly cwd: string; readonly relativePath: string } & WorkspaceFileScope) =>
    optimisticFileFamily(JSON.stringify([target.environmentId, target.cwd, target.relativePath, target.threadId ?? null, target.machine ?? null])),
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
      // Lane RP: the New chat's other machine adds the project on its own host.
      const machine = addProjectMachineFor(target.environmentId);
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID && machine === null) {
        return AsyncResult.failure(Cause.fail(new Error(webT("appError.environmentUnknown"))));
      }
      const port = currentPalettePort();
      if (!port) {
        return AsyncResult.failure(Cause.fail(new Error(webT("appError.hostUnavailable"))));
      }
      const unavailable = machine === null ? port.projectsUnavailable() : null;
      if (unavailable !== null) {
        return AsyncResult.failure(Cause.fail(new Error(webT("sidebar.header.projectsUnavailable", { reason: unavailable }))));
      }
      try {
        const options = target.input.createWorkspaceRootIfMissing ? { createIfMissing: true, title: target.input.title } : undefined;
        const opened = machine === null
          ? await port.openProjectFolder(target.input.workspaceRoot, options)
          : await port.openProjectFolder(target.input.workspaceRoot, options, machine);
        if ("error" in opened) {
          return AsyncResult.failure(Cause.fail(new Error(opened.error)));
        }
        recordCreatedProjectAlias(target.input.projectId, machine !== null ? { ...opened, machine } : opened);
        if (machine !== null) {
          // The draft on that machine lists the new project at once, as does the Run on picker's project line.
          addRemoteNewThreadProject(machine, opened.project);
          const cached = readMachineProjects().get(machine.nodeId);
          const base =
            readNewThreadDraft().machine?.nodeId === machine.nodeId
              ? readNewThreadDraft().hostProjects
              : cached?.status === "ready" && cached.projects
                ? cached.projects
                : [];
          const merged = [...base.filter((p) => p.id !== opened.project.id), opened.project].filter((p) => !p.archivedAt && !p.deletedAt);
          setMachineProjects(machine.nodeId, { status: "ready", at: Date.now(), titles: projectTitles(merged), projects: merged, addProject: true });
          markMachineDispatchHighlight(machine);
          toastManager.add({
            type: "info",
            title: webT("newThread.addProject.remoteAddedToast", {
              project: opened.project.title,
              machine: machine.name.trim() || machine.nodeId,
            }),
            timeout: 3500,
          });
          return AsyncResult.success(undefined);
        }
        const local = readLocalHostProjects();
        if (!local.projects.some((project) => project.id === opened.project.id)) {
          setGoat2HostProjects([...local.projects, opened.project], local.unavailable);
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
    run: async (_registry, target: Target<ProjectUpdateInput>) => {
      if (target.environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error(webT("appError.environmentUnknown"))));
      }
      const client = appAtomRegistry.get(timelineHostAtom);
      if (client === null) {
        return AsyncResult.failure(Cause.fail(new Error(webT("thread.action.notConnected"))));
      }
      return updateProjectOnHost(client, target.input);
    },
  } satisfies AtomCommand<Target<ProjectUpdateInput>, void, Error>,
};
