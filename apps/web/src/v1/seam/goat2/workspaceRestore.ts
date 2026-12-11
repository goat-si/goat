// Bridge v1 workspace reads and restore commands to the GOAT 2 host (C5-37).
import { ThreadWorkspaceStatus, ThreadWorkspaceRestoreResult } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { CommandResult } from "../../../host/wire";
import type { WorkspaceRestoreMode } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "./environment";

export interface WorkspaceRestorePort {
  status(threadId: string): Promise<CommandResult>;
  restore(threadId: string, mode: WorkspaceRestoreMode): Promise<CommandResult>;
  isOpen?: () => boolean;
  subscribeOpen?: (listener: () => void) => () => void;
}
let port: WorkspaceRestorePort | null = null;
let stopPortOpen: (() => void) | null = null;
const listeners = new Set<() => void>();
const notifyListeners = () => {
  for (const listener of listeners) listener();
};
export function installWorkspaceRestorePort(next: WorkspaceRestorePort | null) {
  stopPortOpen?.();
  stopPortOpen = null;
  port = next;
  if (next?.subscribeOpen) {
    stopPortOpen = next.subscribeOpen(notifyListeners);
  }
  notifyListeners();
}

export async function readWorkspaceStatus(client: WorkspaceRestorePort, threadId: string): Promise<ThreadWorkspaceStatus | null> {
  const result = await client.status(threadId);
  if (!result.ok) {
    if (result.error?.reason === "not_available") return null;
    throw new Error(result.error?.message ?? "Could not read the worktree status.");
  }
  return Schema.decodeUnknownSync(ThreadWorkspaceStatus)(result.value?.threadWorkspaceStatus);
}

export async function restoreWorkspace(client: WorkspaceRestorePort, threadId: string, mode: WorkspaceRestoreMode): Promise<ThreadWorkspaceRestoreResult> {
  const result = await client.restore(threadId, mode);
  if (!result.ok) throw new Error(result.error?.message ?? "Could not restore the worktree.");
  return Schema.decodeUnknownSync(ThreadWorkspaceRestoreResult)(result.value?.threadWorkspaceRestore);
}

export function currentWorkspaceRestorePort(): WorkspaceRestorePort {
  if (!port) throw new Error("GOAT is not connected to its host yet.");
  return port;
}

const family = Atom.family((environmentId: string) => Atom.family((threadId: string) => Atom.make((get): AsyncResult.AsyncResult<ThreadWorkspaceStatus | null, Error> => {
  if (environmentId !== GOAT2_ENVIRONMENT_ID) return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
  let generation = 0;
  const refresh = () => {
    const current = ++generation;
    const client = port;
    if (!client) { get.setSelf(AsyncResult.initial(false)); return; }
    if (client.isOpen && !client.isOpen()) { get.setSelf(AsyncResult.initial(true)); return; }
    void readWorkspaceStatus(client, threadId).then(
      value => { if (generation === current) get.setSelf(AsyncResult.success(value)); },
      error => { if (generation === current) get.setSelf(AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))))); },
    );
  };
  listeners.add(refresh);
  get.addFinalizer(() => { generation++; listeners.delete(refresh); });
  refresh();
  return AsyncResult.initial(true);
})));
export const workspaceStatusAtom = (environmentId: string, threadId: string) => family(environmentId)(threadId);
