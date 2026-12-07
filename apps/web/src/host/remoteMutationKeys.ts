// Request keys of mutating commands sent to another machine, held until that machine answers (owner rule #7, R2
// remote parity). A dropped link, a timeout or a lost connection after a command left says nothing about whether it
// ran; asking again with the same key lets the target's request dedupe answer what it already did instead of doing it
// twice (a second skill removal after the folder was made again, a second install).
import type { MachineRef } from "@goat2/contracts-rs";
import { newId } from "./client.ts";

export interface RemoteAnswer {
  readonly ok: boolean;
  readonly error?: { readonly code?: string; readonly reason?: string } | undefined;
}

/** No answer says whether it ran: a dropped link, a timeout or a lost connection after the command left. */
export const outcomeUnknown = (r: RemoteAnswer): boolean => !r.ok && r.error?.code === "unknown_outcome";
/** Refusals made before the target ran anything (this host's or the link's): they say nothing about an earlier try. */
const NOT_FROM_TARGET_CODES = new Set(["unknown_outcome", "unavailable", "timeout"]);
const NOT_FROM_TARGET_REASONS = new Set([
  "remote_outdated", "remote_unreachable", "peer_unreachable", "identity_changed", "no_answer", "disconnected",
]);
/** The target ran the command and answered: ok, or its own refusal. */
export const targetAnswered = (r: RemoteAnswer): boolean =>
  r.ok || (!NOT_FROM_TARGET_CODES.has(r.error?.code ?? "") && !NOT_FROM_TARGET_REASONS.has(r.error?.reason ?? ""));

/** Keys per owner (one HostClient: the connection to this host), then per machine and action. They outlive any one
 * page or hook (closed, machine switched, target offline): the next try of the same action reuses the key. */
const heldKeys = new WeakMap<object, Map<string, string>>();
function keysOf(owner: object): Map<string, string> {
  let keys = heldKeys.get(owner);
  if (!keys) { keys = new Map(); heldKeys.set(owner, keys); }
  return keys;
}

/** The key a call of this action on that machine sends (held from an unanswered try, or new). For tests and callers
 * that show a pending state. */
export function heldRemoteKey(owner: object, machine: MachineRef, action: string): string | undefined {
  return keysOf(owner).get(`${machine.nodeId}:${action}`);
}

/**
 * Sends one mutating command to another machine. The key is reserved before the command leaves and released only by an
 * answer from the target; an unknown outcome is asked once more with the same key. `action` names what is changed
 * and with what (e.g. `remove_global_skill:goat:demo`): a different payload is a different action with its own key.
 */
export async function sendRemoteMutation<R extends RemoteAnswer>(
  owner: object,
  machine: MachineRef,
  action: string,
  send: (clientRequestId: string) => Promise<R>,
): Promise<R> {
  const keys = keysOf(owner);
  const slot = `${machine.nodeId}:${action}`;
  const held = keys.get(slot);
  const clientRequestId = held ?? newId();
  keys.set(slot, clientRequestId);
  let answer: R;
  try {
    answer = await send(clientRequestId);
    // A retry that could not be sent at all (no connection) leaves the first answer: still unknown.
    if (outcomeUnknown(answer)) answer = await send(clientRequestId).catch(() => answer);
  } catch (error) {
    // Never sent: a key reserved only for this call goes; one held from an earlier try stays.
    if (!held && keys.get(slot) === clientRequestId) keys.delete(slot);
    throw error;
  }
  if (targetAnswered(answer) && keys.get(slot) === clientRequestId) keys.delete(slot);
  return answer;
}
