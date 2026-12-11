// Settings › Storage (Neon W8): v1's storage layout (seam goat2/StorageSettingsScreen.tsx) inside the
// [data-v1] boundary, mounting P5-U2's exported DiskUsageSection, WorktreeSettingsSection,
// WorktreeTableSection, and WorktreeCleanupPreviewPanel.
import { StorageSettingsScreen, V1Boundary } from "../surfaces.ts";
import { SETTINGS_STORAGE_PATH } from "./SettingsMode.tsx";
import { DiskUsageSection } from "./storage/DiskUsageSection.tsx";
import { WorktreeCleanupPreviewPanel } from "./storage/WorktreeCleanupPreviewPanel.tsx";
import { WorktreeSettingsSection } from "./storage/WorktreeSettingsSection.tsx";
import { WorktreeTableSection } from "./storage/WorktreeTableSection.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_STORAGE_PATH };

export function StorageSettingsMain({ hash }: { readonly hash?: string | undefined }) {
  useSettingsV1Location(SETTINGS_STORAGE_PATH, hash);

  return (
    <V1Boundary
      data-settings-page="storage"
      style={{
        backgroundColor: "var(--background)",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
      }}
    >
      <StorageSettingsScreen
        diskUsageSection={<DiskUsageSection />}
        renderWorktreeSection={(leadingRow) => (
          <>
            <WorktreeSettingsSection leadingRow={leadingRow} />
            <WorktreeTableSection />
          </>
        )}
        previewPanel={<WorktreeCleanupPreviewPanel />}
      />
    </V1Boundary>
  );
}
