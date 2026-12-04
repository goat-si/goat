import { useCallback, useSyncExternalStore } from "react";
import { getGitPullCapability, subscribeGitPullCapability } from "@goat/client-runtime/goat2/git-pull-capability";

export function useGitPullCapability(environmentId: string): boolean {
  const snapshot = useCallback(() => getGitPullCapability(environmentId), [environmentId]);
  return useSyncExternalStore(subscribeGitPullCapability, snapshot, snapshot);
}
