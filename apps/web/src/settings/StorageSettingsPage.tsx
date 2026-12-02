// Settings › Storage (Neon W8): v1's storage layout (seam goat2/StorageSettingsScreen.tsx) inside the
// [data-v1] boundary, mounting P5-U2's exported DiskUsageSection, WorktreeSettingsSection,
// WorktreeTableSection, and WorktreeCleanupPreviewPanel.
import { useLayoutEffect } from "react";
import { setV1Location, V1Boundary } from "@v1/surfaces";
import { StorageSettingsScreen } from "@v1/surfaces/settings";
import { SETTINGS_PROVIDERS_PATH, SETTINGS_STORAGE_PATH } from "./SettingsMode.tsx";
import { DiskUsageSection } from "./storage/DiskUsageSection.tsx";
import { WorktreeCleanupPreviewPanel } from "./storage/WorktreeCleanupPreviewPanel.tsx";
import { WorktreeSettingsSection } from "./storage/WorktreeSettingsSection.tsx";
import { WorktreeTableSection } from "./storage/WorktreeTableSection.tsx";

export { SETTINGS_STORAGE_PATH };

export function StorageSettingsMain({ hash }: { readonly hash?: string | undefined }) {
  // oxlint-disable-next-line goat/react-effect-budget -- sync lifted v1 router location and hash for SettingsPageLead and #storage-cleanup scroll
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_STORAGE_PATH, ...(hash ? { hash } : {}) });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, [hash]);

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
