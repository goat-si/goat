// GOAT 2 bridge for v1's cleanup report and commands (state/server.ts and settings/WorktreeCleanupPreviewPanel.tsx @ 916b5ccc1b2).
import { useAtomValue } from "@effect/atom-react";
import { WorktreeCleanupPreviewPanel } from "./components/settings/WorktreeCleanupPreviewPanel";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1Boundary } from "./V1Boundary";
import { cleanupReadyAtom, cleanupReportAtom } from "./worktreeCleanupStore.ts";

export {
  cleanupConfirmingAtom,
  cleanupReadyAtom,
  cleanupReportAtom,
  cleanupRunAtom,
  currentCleanupPort,
  installCleanupPort,
  installStorageCleanupSettingsWrite,
  respondToCleanupPreview,
  writeStorageCleanupSettings,
  type CleanupFeed,
  type CleanupPort,
  type CleanupRunProgress,
} from "./worktreeCleanupStore.ts";

/** The host's preview, presented by the lifted v1 panel. */
export function Goat2WorktreeCleanupPreviewPanel() {
  const ready = useAtomValue(cleanupReadyAtom);
  const report = useAtomValue(cleanupReportAtom);
  const preview = report._tag === "Success" ? report.value?.worktreePreview : null;
  if (!ready || !preview) return null;
  return <V1Boundary><WorktreeCleanupPreviewPanel environmentId={GOAT2_ENVIRONMENT_ID} preview={preview} /></V1Boundary>;
}
