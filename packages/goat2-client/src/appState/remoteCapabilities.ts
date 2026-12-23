// Remote host capability flags of each paired GOAT 2 session, read by the phone's thread screens and set by the
// session from host_status (@goat2/client-runtime goat2/session.ts). A new session takes a machine's flag over.
import { createOwnedFlags } from "../capability.ts";

/** Live panel forwarding capability of each paired GOAT 2 session (a new session takes it over). */
const flags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
export function setRemotePanelCapability(environmentId: string, owner: object, supported: boolean): void {
  flags.claim(environmentId, owner, supported);
}
export function clearRemotePanelCapability(environmentId: string, owner: object): void {
  flags.release(environmentId, owner);
}

/**
 * host_status.remoteSideChatFork of each paired GOAT 2 session: that host forks a thread of another machine there
 * (fork_thread with the thread's machine). False before a status and for a host before the flag.
 */
const sideChatForkFlags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
export function setRemoteSideChatForkCapability(environmentId: string, owner: object, supported: boolean): void {
  sideChatForkFlags.claim(environmentId, owner, supported);
}
export function clearRemoteSideChatForkCapability(environmentId: string, owner: object): void {
  sideChatForkFlags.release(environmentId, owner);
}

/**
 * host_status.remoteThreadCommands of each paired GOAT 2 session: that host forwards pin, settle, snooze and rename of
 * a thread on another machine to that machine (commandMethod.ts REMOTE_FORWARDED_COMMANDS). False before a status and
 * for a host before the flag, so a client offers those actions only where they run.
 */
const threadCommandFlags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
export function setRemoteThreadCommandsCapability(environmentId: string, owner: object, supported: boolean): void {
  threadCommandFlags.claim(environmentId, owner, supported);
}
export function clearRemoteThreadCommandsCapability(environmentId: string, owner: object): void {
  threadCommandFlags.release(environmentId, owner);
}
