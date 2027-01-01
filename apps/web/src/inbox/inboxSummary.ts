// The rail's inbox badge count (P4-C entry split): read at boot, so it stays out of the deferred InboxScreen chunk.
import { useAtomValue } from "@effect/atom-react";
import { decisionInbox } from "../state/decisionInbox";
import { GOAT2_ENVIRONMENT_ID as environmentId } from "../environment.ts";
import { useEnvironment } from "../state/environments.ts";
import { currentCleanupKey } from "../worktreeCleanupStore.ts";
import { serverEnvironment } from "../state/server.ts";

const EMPTY_CLEANUP_INPUT = {};
const LOCAL_CLEANUP_TARGET = { environmentId, input: EMPTY_CLEANUP_INPUT } as const;

export function usePendingCleanup() {
  const environment = useEnvironment(environmentId);
  const allowed = useAtomValue(serverEnvironment.respondWorktreeCleanupPreview.permissionAtom(environmentId));
  const report = useAtomValue(serverEnvironment.storageCleanupReport(LOCAL_CLEANUP_TARGET));
  const preview = report._tag === "Success" ? report.value?.worktreePreview : null;
  if (!allowed || environment?.connection.phase !== "connected" ||
    !environment.serverConfig?.environment.capabilities.worktreeRestore || preview?.seenAt !== null) return null;
  const key = currentCleanupKey(preview.id);
  return key ? { key, id: preview.id, plannedCount: preview.plannedCount } : null;
}

export function useInboxSummary(): { readonly count: number; readonly total: number } {
  const { count, total } = useAtomValue(decisionInbox.summaryAtom);
  const extra = usePendingCleanup() ? 1 : 0;
  return { count: count + extra, total: total + extra };
}
