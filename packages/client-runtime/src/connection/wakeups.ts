import * as Context from "effect/Context";
import * as Layer from "effect/Layer";
import type * as Stream from "effect/Stream";

/**
 * Quiet-resume hold before treating an active socket as stale or showing reconnecting chrome.
 * Prevents resume storms and UI flicker on brief foreground transitions.
 */
export const QUIET_RESUME_MS = 5_000;

export type ConnectionWakeup =
  | "suspend"
  /**
   * The app went to the background (mobile). Connected sockets stay open, but no redial timer, health-check tick or
   * upgrade dial runs until a foreground wakeup (application-active*) or an explicit connect or retry.
   */
  | "background"
  | "application-active"
  | "application-active-probe"
  | "application-active-long"
  | "credentials-changed"
  | "network-changed";

function isApplicationActiveWakeup(reason: ConnectionWakeup): boolean {
  return (
    reason === "application-active" ||
    reason === "application-active-probe" ||
    reason === "application-active-long"
  );
}

export function resetsRetryBackoff(reason: ConnectionWakeup): boolean {
  return isApplicationActiveWakeup(reason) || reason === "network-changed";
}

export function shouldProbeActiveSocket(reason: ConnectionWakeup, active: boolean): boolean {
  if (!active) return false;
  return isApplicationActiveWakeup(reason) || reason === "network-changed";
}

export function shouldResubscribeAfterWakeup(reason: ConnectionWakeup): boolean {
  // Routine focus/background-resume probes verify active socket liveness via `connectedLease`;
  // a dead socket opens a replacement session and resumes from its saved cursor automatically.
  // Tearing down live subscriptions on every foreground transition causes N-way resync storms.
  return reason === "application-active" || reason === "application-active-long";
}

export class ConnectionWakeups extends Context.Service<
  ConnectionWakeups,
  {
    readonly changes: Stream.Stream<ConnectionWakeup>;
  }
>()("@goat/client-runtime/connection/wakeups/ConnectionWakeups") {}

const make = (service: ConnectionWakeups["Service"]) => ConnectionWakeups.of(service);

export const layer = (service: ConnectionWakeups["Service"]) =>
  Layer.succeed(ConnectionWakeups, make(service));
