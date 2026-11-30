// Seam (lane F / Wave 2C): replaces v1 apps/web/src/state/projects.ts @916b5cc.
// Wires projectEnvironment.writeFile ("Save to workspace" in ProposedPlanCard) to GOAT 2's host
// `workspace_write_file` command with safe relative path validation; returns a clear error when
// disconnected or refused by the host (e.g. demo host).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { AtomCommand, AtomCommandResult } from "@goat/client-runtime/state/runtime";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems.ts";
import { resolveSafeWorkspaceRelativePath } from "../goat2/timeline/assetUrl.ts";

export interface WriteWorkspaceFileInput {
  readonly environmentId?: string;
  readonly input?: {
    readonly cwd?: string;
    readonly relativePath?: string;
    readonly contents?: string;
    readonly expectedVersion?: string;
  };
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const searchEntries = Atom.family((_target: any) =>
  Atom.make(AsyncResult.failure<any, Error>(Cause.fail(new Error("Workspace search is not available yet.")))),
);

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

export const projectEnvironment: {
  readonly writeFile: AtomCommand<unknown, { readonly relativePath: string }, Error>;
  readonly searchEntries: typeof searchEntries;
} = {
  searchEntries,
  writeFile: {
    label: "project:write-file",
    run: (_registry, arg: unknown) => runWriteWorkspaceFile((arg ?? {}) as WriteWorkspaceFileInput),
  },
};
