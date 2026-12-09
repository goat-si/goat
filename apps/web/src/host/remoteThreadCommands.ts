// Whether this host forwards the thread commands of REMOTE_THREAD_OPS that need host status remoteThreadCommands
// (model/mode changes, queue edits, rename, settle/snooze/pin, ...) to a remote thread's machine. Controls of a thread
// on another machine work when this is true and say why when it is false (an older host).
import { useSyncExternalStore } from "react";
import { useClient } from "./HostProvider.tsx";

/** Whether this host reads a remote thread's skills from its machine (host status remoteSkills). */
export function useRemoteSkills(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteSkills() === true,
    () => false,
  );
}

/** Whether this host forwards Approve & Run of a remote thread's setup script or Git hook (host status remoteWorktreeScripts). */
export function useRemoteWorktreeScripts(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteWorktreeScripts() === true,
    () => false,
  );
}

/** Whether this host forwards delete and archive of a remote thread to its machine (host status remoteDeleteArchive). */
export function useRemoteDeleteArchive(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteDeleteArchive() === true,
    () => false,
  );
}

/** Whether this host forwards a remote thread's pinned reorder and held-turn stop (host status remoteMoreThreadCommands). */
export function useRemoteMoreThreadCommands(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteMoreThreadCommands() === true,
    () => false,
  );
}

export function useRemoteThreadCommands(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteThreadCommands() === true,
    () => false,
  );
}

/** host status remoteThreadCommands as the host said it: null until a host status arrives (remoteActionDetail's wording). */
export function useRemoteThreadCommandsFlag(): boolean | null {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteThreadCommands(),
    () => null,
  );
}

