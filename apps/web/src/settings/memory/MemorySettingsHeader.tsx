import { localizeHostError } from "../../i18n/hostErrors";
// Header, status states, and 3-tab neutral segmented control for Settings > Memory.
import type { KeyboardEvent } from "react";
import type { MemoryStatusFeed, MemoryStatusSnapshot } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { SettingsScopeSentence } from "../settingsScope.tsx";
import {
  CheckIcon,
  ClockIcon,
  CopyIcon,
  FileTextIcon,
  FolderOpenIcon,
  SlidersIcon,
} from "./memoryIcons.tsx";

export type MemorySettingsTab = "overview" | "history" | "configure";

const TAB_ORDER: readonly MemorySettingsTab[] = ["overview", "history", "configure"];

export interface MemorySettingsHeaderProps {
  readonly feed: MemoryStatusFeed;
  readonly status: MemoryStatusSnapshot | null;
  readonly activeTab: MemorySettingsTab;
  readonly hasMemoryRootPath: boolean;
  readonly desktopRevealAvailable: boolean;
  readonly folderFeedback: string | null;
  readonly headerSaving: boolean;
  readonly headerError: string | null;
  readonly onOpenFolder: () => void;
  readonly onToggleMemoryEnabled: (next: boolean) => void;
  readonly onSelectTab: (tab: MemorySettingsTab) => void;
}

function LoadingSkeleton() {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div className="memory-skeleton" style={{ height: 46, borderRadius: 10, width: "100%" }} />
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "minmax(210px, 250px) minmax(0, 1fr)",
          gap: 14,
          minHeight: 300,
        }}
      >
        <div className="memory-skeleton" style={{ height: 300, borderRadius: 12 }} />
        <div className="memory-skeleton" style={{ height: 300, borderRadius: 12 }} />
      </div>
    </div>
  );
}

export function MemorySettingsHeader({
  feed,
  status,
  activeTab,
  hasMemoryRootPath,
  desktopRevealAvailable,
  folderFeedback,
  headerSaving,
  headerError,
  onOpenFolder,
  onToggleMemoryEnabled,
  onSelectTab,
}: MemorySettingsHeaderProps) {
  const webT = useWebT();

  const handleTabKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    current: MemorySettingsTab,
  ) => {
    const selectAndFocus = (tab: MemorySettingsTab) => {
      onSelectTab(tab);
      document.getElementById(`memory-tab-${tab}`)?.focus();
    };
    const idx = TAB_ORDER.indexOf(current);
    if (event.key === "ArrowRight") {
      event.preventDefault();
      const next = TAB_ORDER[(idx + 1) % TAB_ORDER.length];
      if (next) selectAndFocus(next);
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      const prev = TAB_ORDER[(idx - 1 + TAB_ORDER.length) % TAB_ORDER.length];
      if (prev) selectAndFocus(prev);
    } else if (event.key === "Home") {
      event.preventDefault();
      selectAndFocus("overview");
    } else if (event.key === "End") {
      event.preventDefault();
      selectAndFocus("configure");
    }
  };

  return (
    <>
      <header
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 16,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h1 style={{ ...text(20, INK, 600), textWrap: "balance", margin: 0 }}>
            {webT("settings.memory.title")}
          </h1>
          <p style={{ ...text(13, MUTED), maxWidth: "65ch", margin: 0 }}>
            {webT("settings.memory.subtitle")}
          </p>
        </div>
        {status ? (
          <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap", flexShrink: 0 }}>
            {hasMemoryRootPath ? (
              <button
                type="button"
                className="memory-chip-btn"
                data-memory-open-folder=""
                onClick={onOpenFolder}
                style={{
                  all: "unset",
                  boxSizing: "border-box",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  height: 30,
                  paddingInline: 10,
                  borderRadius: 8,
                  border: "1px solid var(--goat2-border-strong, #DADADA)",
                  backgroundColor: "var(--goat2-surface, #FFFFFF)",
                  cursor: "pointer",
                  ...text(12, INK, 500),
                }}
              >
                {folderFeedback ? (
                  <CheckIcon size={14} />
                ) : desktopRevealAvailable ? (
                  <FolderOpenIcon size={14} />
                ) : (
                  <CopyIcon size={14} />
                )}
                <span>{folderFeedback ?? webT("settings.memory.openFolder")}</span>
              </button>
            ) : null}

            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span style={text(13, INK, 500)}>{webT("settings.memory.useInConversations")}</span>
              <Toggle
                label={webT("settings.memory.useInConversations")}
                on={status.enabled}
                disabled={headerSaving || feed.state !== "ready"}
                onChange={onToggleMemoryEnabled}
              />
            </div>
          </div>
        ) : null}
      </header>
      <SettingsScopeSentence compact />

      {headerError ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          {headerError}
        </div>
      ) : null}

      {feed.state === "disconnected" ? (
        <div
          role="status"
          data-memory-disconnected=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 10,
            padding: "10px 14px",
            ...text(12, "var(--goat2-status-warn, #C27A0E)", 500),
          }}
        >
          {feed.message ? localizeHostError(feed.message) : webT("settings.memory.disconnected")}
        </div>
      ) : null}

      {feed.state === "loading" && !status ? (
        <section
          aria-label={webT("settings.memory.statusAria")}
          data-memory-loading=""
          style={{ display: "flex", flexDirection: "column", gap: 12 }}
        >
          <span style={text(13, MUTED)}>{webT("settings.memory.loading")}</span>
          <LoadingSkeleton />
        </section>
      ) : null}

      {feed.state === "unavailable" && !status ? (
        <section
          aria-label={webT("settings.memory.unavailableAria")}
          data-memory-unavailable=""
          style={{
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            borderRadius: 12,
            padding: "20px 18px",
            display: "flex",
            flexDirection: "column",
            gap: 6,
          }}
        >
          <div style={text(14, INK, 600)}>{webT("settings.memory.unavailable")}</div>
          {feed.message && feed.message !== "Memory is not available on this host yet." ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>{feed.message}</p>
          ) : null}
        </section>
      ) : null}

      {status ? (
        <div
          role="tablist"
          aria-label={webT("settings.memory.tabsAria")}
          data-memory-tabs=""
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 4,
            padding: 3,
            borderRadius: 10,
            backgroundColor: "var(--goat2-surface-subtle, #F5F5F5)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            alignSelf: "flex-start",
          }}
        >
          {(
            [
              { id: "overview", label: webT("settings.memory.tab.overview"), icon: <FileTextIcon size={14} /> },
              { id: "history", label: webT("settings.memory.tab.history"), icon: <ClockIcon size={14} /> },
              { id: "configure", label: webT("settings.memory.tab.configure"), icon: <SlidersIcon size={14} /> },
            ] as const
          ).map((tab) => {
            const selected = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                id={`memory-tab-${tab.id}`}
                aria-selected={selected}
                aria-controls={`memory-panel-${tab.id}`}
                tabIndex={selected ? 0 : -1}
                data-memory-tab={tab.id}
                className="memory-tab"
                onClick={() => onSelectTab(tab.id)}
                onKeyDown={(event) => handleTabKeyDown(event, tab.id)}
                style={{
                  all: "unset",
                  boxSizing: "border-box",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  height: 30,
                  paddingInline: 12,
                  borderRadius: 7,
                  cursor: "pointer",
                  backgroundColor: selected ? "var(--goat2-surface, #FFFFFF)" : "transparent",
                  boxShadow: selected
                    ? "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset"
                    : "none",
                  ...text(13, selected ? INK : MUTED, selected ? 600 : 500),
                }}
              >
                {tab.icon}
                <span>{tab.label}</span>
              </button>
            );
          })}
        </div>
      ) : null}
    </>
  );
}
