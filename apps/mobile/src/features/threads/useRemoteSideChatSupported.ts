import {
  remoteSideChatForkCapability,
  subscribeRemoteSideChatForkCapability,
} from "@goat/client-runtime/goat2/machine-identity";
import type { EnvironmentId } from "@goat/contracts";
import { useSyncExternalStore } from "react";

/**
 * Whether the paired host forwards side chat starts and forks to the thread's owning machine
 * (`host_status.remoteSideChatFork`); false while unknown.
 */
export function useRemoteSideChatSupported(environmentId: EnvironmentId | null): boolean {
  return useSyncExternalStore(
    subscribeRemoteSideChatForkCapability,
    () => remoteSideChatForkCapability(environmentId),
    () => false,
  );
}
