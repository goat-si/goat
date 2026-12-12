import {
  GOAT2_NEW_FOLDER_METHODS,
  type CreateDirectoryInput,
  type DirectoryBrowseEntry,
  type WorkspaceCreateDirectoryInput,
  type WorkspaceDirectoryCreated,
} from "@goat2/client/new-folder";
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../connection/runtime";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

/** No session yet (`not_connected`), or a session without the method (`unsupported`: not a GOAT 2 host). */
export class NewFolderUnavailableError extends Data.TaggedError("NewFolderUnavailableError")<{
  readonly reason: "not_connected" | "unsupported";
}> {}

function callNewFolder(method: string, input: unknown) {
  return Effect.gen(function* () {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new NewFolderUnavailableError({ reason: "not_connected" }));
    }
    const call = (session.value.client as unknown as DynamicClient)[method];
    if (typeof call !== "function") {
      return yield* Effect.fail(new NewFolderUnavailableError({ reason: "unsupported" }));
    }
    return yield* call(input);
  });
}

/**
 * Files viewer New folder (#5382): `workspace_create_directory` in the thread's workspace (`a/b` nests). A refusal
 * fails with the host's Goat2CommandError (lib/newFolder.ts turns its reason into a sentence).
 */
export const createWorkspaceFolderCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "create workspace folder",
  execute: (input: WorkspaceCreateDirectoryInput) =>
    callNewFolder(GOAT2_NEW_FOLDER_METHODS.workspaceCreateDirectory, input).pipe(
      Effect.map((value) => value as WorkspaceDirectoryCreated),
    ),
});

/** Add project's folder browser New folder (#5382): `create_directory` in the browsed folder on the paired host. */
export const createBrowsedFolderCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "create folder",
  execute: (input: CreateDirectoryInput) =>
    callNewFolder(GOAT2_NEW_FOLDER_METHODS.createDirectory, input).pipe(
      Effect.map((value) => value as DirectoryBrowseEntry),
    ),
});
