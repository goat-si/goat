// Five classes of a paired machine's direct connection as the phone can observe them (Part 8 TS-4): a live session's
// path, the candidates it raced, whether this phone is on a tailnet, the device's network and how the last attempt
// ended. Pure TypeScript; the phone and web render the copy. "auth-mismatch" covers the Noise refusal (4401: this phone
// is not listed, the invite or channel does not match); Pen direct paths carry no TLS, Noise authenticates them.

import { isTailnetCandidate } from "./directRoutes.ts";

export type DirectDiagnosisKind = "direct" | "relay-only" | "tailnet-unreachable" | "auth-mismatch" | "offline";

export type DirectDiagnosisReason =
  | "direct"
  | "no-candidates"
  | "host-off"
  | "phone-tailnet-off"
  | "relay-first"
  | "machine-silent"
  | "not-listed"
  | "not-admitted"
  | "goat-not-running"
  | "phone-offline"
  | "machine-offline"
  | "machine-unreachable";

export interface DirectDiagnosis {
  readonly kind: DirectDiagnosisKind;
  readonly reason: DirectDiagnosisReason;
}

/**
 * How the last failed attempt ended, from the Pen bridge's sentinels (named after the Go client's ErrNotListed,
 * ErrNotAdmitted, ErrNotRegistered, ErrNodeOffline, ErrNodeBusy, ErrRelayOverCap): not-listed is the node's definite answer; a plain
 * not-admitted (a node before contract v1.8) may also mean GOAT is not registered there; unreachable is nothing answering
 * in time; other is anything the phone cannot name.
 */
export type DirectFailure =
  | "not-listed"
  | "not-admitted"
  | "unregistered"
  | "node-offline"
  | "unreachable"
  | "busy"
  | "over-cap"
  | "other";

export interface DirectDiagnosisInput {
  /** The device's network; null while unknown. */
  readonly deviceOnline: boolean | null;
  readonly connected: boolean;
  /** The live session's path; null while unknown or not connected. */
  readonly path: "direct" | "relay" | null;
  /** The direct candidates the phone dials (canonical, see directRoutes). */
  readonly candidates: ReadonlyArray<string>;
  readonly hasRelays: boolean;
  /** Whether a local interface holds a Tailscale address; null while unknown. */
  readonly phoneTailnet: boolean | null;
  /** host_status.lanConnections.mode of the machine, when the phone has read it. */
  readonly hostMode?: "off" | "tailnet" | "lan" | null;
  /** How the last attempt failed; null while none has. */
  readonly failure: DirectFailure | null;
}

/** The class and its reason, or null when the phone cannot tell yet. */
export function diagnoseDirect(input: DirectDiagnosisInput): DirectDiagnosis | null {
  if (input.deviceOnline === false) return { kind: "offline", reason: "phone-offline" };
  const tailnet = input.candidates.some(isTailnetCandidate);
  const onlyTailnet = tailnet && input.candidates.every(isTailnetCandidate);
  if (input.connected) {
    if (input.path === "direct") return { kind: "direct", reason: "direct" };
    if (input.path !== "relay") return null;
    if (input.candidates.length === 0) return { kind: "relay-only", reason: "no-candidates" };
    if (input.hostMode === "off") return { kind: "relay-only", reason: "host-off" };
    if (onlyTailnet && input.phoneTailnet === false) return { kind: "relay-only", reason: "phone-tailnet-off" };
    // The relays join 100 ms after the direct candidates: a direct path may still have been on its way.
    return { kind: "relay-only", reason: "relay-first" };
  }
  switch (input.failure) {
    case null:
    case "busy":
    case "over-cap":
    case "other":
      return null;
    case "not-listed":
    case "not-admitted":
      return { kind: "auth-mismatch", reason: input.failure };
    case "unregistered":
      return { kind: "offline", reason: "goat-not-running" };
    case "node-offline":
      // A relay's own answer: the machine is not connected to it, whatever the direct candidates did.
      return { kind: "offline", reason: "machine-offline" };
    case "unreachable":
      break;
  }
  if (tailnet) {
    return { kind: "tailnet-unreachable", reason: onlyTailnet && input.phoneTailnet === false ? "phone-tailnet-off" : "machine-silent" };
  }
  return { kind: "offline", reason: "machine-unreachable" };
}
