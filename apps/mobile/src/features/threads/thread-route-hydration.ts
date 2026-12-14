import type { EnvironmentConnectionPhase } from "@goat2/client-runtime/connection";
import type { EnvironmentShellStatus } from "@goat2/client-runtime/state/shell";
import type { EnvironmentThreadStatus } from "@goat2/client-runtime/state/threads";
import * as Option from "effect/Option";
import { decodeRemoteMachineThreadId } from "@goat2/client";


export function threadRouteIsHydrating(input: {
  readonly isLoadingConnections: boolean;
  readonly environmentRegistered: boolean;
  readonly localCacheRead: boolean;
  readonly connectionState: EnvironmentConnectionPhase;
  readonly shellStatus: EnvironmentShellStatus;
  readonly shellHasError: boolean;
  readonly detailStatus: EnvironmentThreadStatus;
  readonly detailHasError: boolean;
}): boolean {
  if (input.detailStatus === "deleted" || input.detailHasError) {
    return false;
  }
  if (input.isLoadingConnections) {
    return true;
  }
  if (!input.environmentRegistered) {
    return false;
  }
  if (!input.localCacheRead) {
    return true;
  }
  if (input.shellHasError) {
    return false;
  }
  // Only a first attempt is worth waiting out; a reconnecting environment has already failed.
  if (
    input.connectionState === "available" ||
    input.connectionState === "offline" ||
    input.connectionState === "reconnecting" ||
    input.connectionState === "error"
  ) {
    return false;
  }
  return (
    input.connectionState === "connecting" ||
    input.shellStatus === "synchronizing" ||
    (input.connectionState === "connected" && input.shellStatus === "empty") ||
    input.detailStatus === "synchronizing" ||
    (input.connectionState === "connected" && input.detailStatus === "empty")
  );
}

/**
 * Replacing the route with a draft can't be undone, so a thread that may still arrive keeps its
 * route: a reconnecting environment often delivers it moments later, and Reconnect starts a
 * fresh connecting attempt.
 */
export function threadRouteOpensDraft(input: {
  readonly connectionState: EnvironmentConnectionPhase;
  readonly detailStatus: EnvironmentThreadStatus;
  /** The route's thread id; a thread another machine relays never turns into a draft here. */
  readonly threadId?: string;
}): boolean {
  // The environment knows a relayed thread only while that machine is linked, so "not found" there is no proof it is
  // gone, and a draft would start a new thread on this machine instead (device bug: a remote link opened New thread).
  if (input.threadId !== undefined && decodeRemoteMachineThreadId(input.threadId) !== null) {
    return false;
  }
  if (input.detailStatus === "deleted") {
    return true;
  }
  if (input.threadId !== undefined && input.connectionState !== "connected") return false;
  return input.connectionState !== "reconnecting" && input.connectionState !== "connecting";
}

/**
 * A thread keeps its sync error until the new connection resubscribes, so the first renders after
 * a reconnect still show the old connection's error. Only an error the live connection reported
 * counts.
 */
export function threadDetailErrorIsCurrent<E>(input: {
  readonly connectionState: EnvironmentConnectionPhase;
  readonly error: Option.Option<E>;
  readonly errorBeforeConnected: Option.Option<E>;
}): boolean {
  return (
    Option.isSome(input.error) &&
    !(input.connectionState === "connected" && input.error === input.errorBeforeConnected)
  );
}
