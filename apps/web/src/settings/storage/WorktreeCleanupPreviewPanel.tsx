import { V1WorktreeCleanupPreviewPanel } from "../../surfaces.settings.ts";

/** Mount inside Settings > Storage's cleanup section.
 * Give that section id="storage-cleanup" so Review scrolls to it.
 * The panel reads the current host and hides itself without a preview. */
export function WorktreeCleanupPreviewPanel() {
  return <V1WorktreeCleanupPreviewPanel />;
}
