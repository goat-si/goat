import { useCallback, useSyncExternalStore } from "react";
import { getGitPullCapability, subscribeGitPullCapability } from "@goat2/client/git-pull-capability";

export function useGitPullCapability(environmentId: string): boolean {
  const snapshot = useCallback(() => getGitPullCapability(environmentId), [environmentId]);
  return useSyncExternalStore(subscribeGitPullCapability, snapshot, snapshot);
}
