// Checkpoint Restore/Undo and Turn Fork into a new worktree on a thread that runs on another machine. The connected
// host forwards the turn list (`vcs_diff`, host status remotePanels), `revert_checkpoint` (remoteThreadCommands) and
// `fork_thread` with a worktree (remoteSideChatFork) to the thread's machine (REMOTE_THREAD_OPS in
// packages/contracts-rs/src/remoteThreadOps.ts; goat2-host-peer thread_commands.rs and rpc.rs field allowlists), so these
// controls show there as they do for a thread on this machine. A host without the flag keeps the control hidden.
import { useSyncExternalStore } from "react";

export interface RemoteCheckpointControls {
  /** Edit from here, Roll back, Restore and Undo of a workspace checkpoint. */
  readonly rollback: boolean;
  /** Fork from here in a new worktree. */
  readonly worktreeFork: boolean;
}

/** The parts of the host client this reads; fakes in tests may lack some, which then read as unsupported. */
export interface RemoteCheckpointClient {
  readonly watchHostStatus?: (cb: (status: unknown) => void) => () => void;
  readonly hasRemotePanelsCapability?: () => boolean;
  readonly remoteThreadCommands?: () => boolean | null;
  readonly remoteSideChatFork?: () => boolean | null;
  readonly remoteConversationBranching?: () => boolean | null;
}

const LOCAL: RemoteCheckpointControls = { rollback: true, worktreeFork: true };
const NONE: RemoteCheckpointControls = { rollback: false, worktreeFork: false };
const ROLLBACK_ONLY: RemoteCheckpointControls = { rollback: true, worktreeFork: false };
const WORKTREE_FORK_ONLY: RemoteCheckpointControls = { rollback: false, worktreeFork: true };
const noSubscribe = () => () => {};
const subscribers = new WeakMap<RemoteCheckpointClient, (cb: () => void) => () => void>();

function subscriber(client: RemoteCheckpointClient): (cb: () => void) => () => void {
  const watch = client.watchHostStatus;
  if (typeof watch !== "function") return noSubscribe;
  let sub = subscribers.get(client);
  if (!sub) {
    sub = (cb) => watch.call(client, () => cb());
    subscribers.set(client, sub);
  }
  return sub;
}

/** Which checkpoint controls a thread on another machine gets from this host (bit 1 rollback, bit 2 worktree fork). */
export function remoteCheckpointBits(client: RemoteCheckpointClient | null, hasMachine: boolean): number {
  if (client === null || !hasMachine) return 0;
  const panels = client.hasRemotePanelsCapability?.() === true;
  const rollback = panels && client.remoteThreadCommands?.() === true;
  const worktreeFork = client.remoteSideChatFork?.() === true;
  return (rollback ? 1 : 0) | (worktreeFork ? 2 : 0);
}

/**
 * The checkpoint controls of a thread: every one on this machine's threads, and on a remote thread (`remote`) the ones
 * this host forwards to its machine. `hasMachine` is false while a remote thread's card (and so its machine) is unknown.
 */
export function useRemoteCheckpointControls(
  client: RemoteCheckpointClient | null,
  remote: boolean,
  hasMachine: boolean,
): RemoteCheckpointControls {
  const bits = useSyncExternalStore(
    remote && client !== null ? subscriber(client) : noSubscribe,
    () => (remote ? remoteCheckpointBits(client, hasMachine) : 3),
    () => (remote ? 0 : 3),
  );
  if (!remote || bits === 3) return LOCAL;
  return bits === 1 ? ROLLBACK_ONLY : bits === 2 ? WORKTREE_FORK_ONLY : NONE;
}

/**
 * Whether Edit and the version switcher work on a remote thread: this host forwards them to the thread's machine
 * (host status remoteConversationBranching, read again on every host status, so a late status shows them at once).
 */
export function useRemoteBranching(client: RemoteCheckpointClient | null, remote: boolean, machineKnown: boolean): boolean {
  return useSyncExternalStore(
    remote && client !== null ? subscriber(client) : noSubscribe,
    () => remote && machineKnown && client?.remoteConversationBranching?.() === true,
    () => false,
  );
}
