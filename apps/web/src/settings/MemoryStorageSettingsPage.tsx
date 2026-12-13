// Settings › Memory & Storage (Workspace group): 3-tab surface uniting Memory, Storage, and Archived Threads.
import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { ArchivedThreadsMain } from "./ArchivedThreadsPage.tsx";
import { MemorySettingsMain } from "./MemorySettingsPage.tsx";
import type { MemoryStorageTab } from "./SettingsMode.tsx";
import {
  SETTINGS_MEMORY_EDITORIAL_MAX_WIDTH,
  SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
  SettingsSegmentTabs,
} from "./SettingsPageShell.tsx";
import { StorageSettingsMain } from "./StorageSettingsPage.tsx";

export interface MemoryStorageSettingsMainProps {
  readonly tab?: MemoryStorageTab | undefined;
  readonly onSelectTab?: ((tab: MemoryStorageTab) => void) | undefined;
  readonly hash?: string | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  readonly onDeletedThread?: ((threadId: string) => void) | undefined;
}

export function MemoryStorageSettingsMain({
  tab,
  onSelectTab,
  hash,
  onOpenThread,
  onDeletedThread,
}: MemoryStorageSettingsMainProps = {}) {
  const webT = useWebT();
  const [localTab, setLocalTab] = useState<MemoryStorageTab>(tab ?? "memory");
  const activeTab: MemoryStorageTab = tab ?? localTab;

  const handleSelectTab = (next: MemoryStorageTab) => {
    setLocalTab(next);
    onSelectTab?.(next);
  };

  const tabBarWidth =
    activeTab === "memory" ? SETTINGS_MEMORY_EDITORIAL_MAX_WIDTH : SETTINGS_SINGLE_COLUMN_MAX_WIDTH;

  return (
    <div
      data-settings-page="memory-storage"
      data-memory-storage-tab={activeTab}
      style={{
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          marginInline: "auto",
          maxWidth: tabBarWidth,
          padding: "20px 28px 0",
          width: "100%",
        }}
      >
        <SettingsSegmentTabs
          dataGroup="memory-storage"
          ariaLabel={webT("settings.section.memoryStorage")}
          activeId={activeTab}
          onSelect={handleSelectTab}
          tabs={[
            { id: "memory", label: webT("settings.section.memory") },
            { id: "storage", label: webT("settings.section.storage") },
            { id: "archived", label: webT("settings.section.archivedThreads") },
          ]}
        />
      </div>

      {activeTab === "storage" ? (
        <div key="storage" id="storage" data-settings-tab-panel="storage" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <StorageSettingsMain hash={hash} />
        </div>
      ) : activeTab === "archived" ? (
        <div key="archived" id="archived" data-settings-tab-panel="archived" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <ArchivedThreadsMain {...(onDeletedThread ? { onDeleted: onDeletedThread } : {})} />
        </div>
      ) : (
        <div key="memory" id="memory" data-settings-tab-panel="memory" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <MemorySettingsMain onOpenThread={onOpenThread} />
        </div>
      )}
    </div>
  );
}
