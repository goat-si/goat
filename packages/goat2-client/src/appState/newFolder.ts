// New folder over the GOAT 2 phone socket (#5382; host side #5366): the method names, inputs, frames and answers the
// phone's Files viewer (`workspace_create_directory`) and Add project folder browser (`create_directory`) share with
// the session. A paired phone needs `filesystem:write` on its own host for both; `create_directory` naming another
// machine stays desktop-only (crates/goat2-host-ws/src/ws/phone_policy.rs), so its frame never carries `machine`.
// The session's methods are in @goat2/client-runtime (goat2/workspaceMethods.ts).
import type {
  ClientFrame,
  CommandValue,
  DirectoryBrowseEntry,
  WorkspaceDirectoryCreated,
} from "@goat2/contracts-rs";

export type { DirectoryBrowseEntry, WorkspaceDirectoryCreated } from "@goat2/contracts-rs";

export const GOAT2_NEW_FOLDER_METHODS = {
  workspaceCreateDirectory: "goat2.workspaceCreateDirectory",
  createDirectory: "goat2.createDirectory",
} as const;

export interface WorkspaceCreateDirectoryInput {
  /** The thread's workspace folder as the tree lists it; the host resolves the thread's own folder. */
  readonly cwd: string;
  /** A remote thread's id ('goat2-remote:<node>:<thread>') is routed to its machine by the wire. */
  readonly threadId: string;
  /** Relative to the workspace; `a/b` makes both. */
  readonly relativePath: string;
}

export interface CreateDirectoryInput {
  /** The folder being browsed, as browse_directory takes it (`~/` and absolute paths). */
  readonly parentPath: string;
  /** One plain folder name. */
  readonly name: string;
}

type CommandFrame<Type extends ClientFrame["type"]> = Omit<
  Extract<ClientFrame, { type: Type }>,
  "reqId" | "clientRequestId"
>;

export function workspaceCreateDirectoryFrame(
  input: WorkspaceCreateDirectoryInput,
): CommandFrame<"workspace_create_directory"> {
  return {
    type: "workspace_create_directory",
    cwd: input.cwd,
    threadId: input.threadId,
    relativePath: input.relativePath,
  };
}

export function createDirectoryFrame(input: CreateDirectoryInput): CommandFrame<"create_directory"> {
  return { type: "create_directory", parentPath: input.parentPath, name: input.name };
}

/** The folder `workspace_create_directory` made, relative to the workspace; null when the answer has none. */
export function workspaceDirectoryCreated(
  value: CommandValue | null | undefined,
): WorkspaceDirectoryCreated | null {
  const made = value?.workspaceDirectoryCreated;
  return made ? { relativePath: made.relativePath } : null;
}

/** The folder `create_directory` made, by name and full path; null when the answer has none. */
export function directoryCreated(value: CommandValue | null | undefined): DirectoryBrowseEntry | null {
  const made = value?.directoryCreated;
  return made ? { name: made.name, fullPath: made.fullPath } : null;
}
