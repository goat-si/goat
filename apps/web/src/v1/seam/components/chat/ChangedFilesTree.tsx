// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/ChangedFilesTree.tsx @916b5cc. GOAT 2 has no turn diffs yet (turnDiffSummaries is empty), so the changed-files card never shows.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo } from "react";

export const ChangedFilesCard = memo(function ChangedFilesCard(_props: {
  readonly onOpenTurnDiff: (runId: never, filePath?: string) => void;
  readonly onFileContextMenu?: ((filePath: string, event: { clientX: number; clientY: number }) => void) | undefined;
} & Record<string, unknown>): null {
  return null;
});
