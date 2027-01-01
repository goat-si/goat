// The rail's inbox badge count (P4-C entry split): read at boot, so it stays out of the deferred InboxScreen chunk.
import { useAtomValue } from "@effect/atom-react";
import { decisionInbox } from "../state/decisionInbox";
import { GOAT2_ENVIRONMENT_ID as environmentId } from "../environment.ts";
import { useEnvironment } from "../state/environments.ts";
import { pendingCleanupAtom } from "../worktreeCleanupStore.ts";

export function usePendingCleanup() {
  const pending = useAtomValue(pendingCleanupAtom);
  // Subscribe to the environment only while an unseen preview exists so idle boot does not re-render Workspace.
  const environment = useEnvironment(pending ? environmentId : null);
  if (!pending || environment?.connection.phase !== "connected" ||
    !environment.serverConfig?.environment.capabilities.worktreeRestore) return null;
  return pending;
}

export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  const extra = usePendingCleanup() ? 1 : 0;
  return { count: count + extra, total: total + extra };
}
