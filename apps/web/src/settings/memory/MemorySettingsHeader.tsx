import { localizeHostError } from "../../i18n/hostErrors";
// Header and status states for Settings > Memory. The page is the overview; History and Configure open from the title row
// and a Back control returns.
import type { MemoryStatusFeed, MemoryStatusSnapshot } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { Button } from "../../components/ui/button.tsx";
import { SettingsSubpageBackButton } from "../SettingsPageShell.tsx";
import { SettingsScopeSentence } from "../settingsScope.tsx";
import {
  CheckIcon,
  ClockIcon,
  CopyIcon,
  FolderOpenIcon,
  SlidersIcon,
} from "./memoryIcons.tsx";
import { CARD_SURFACE } from "../../cardSurface.ts";

export type MemorySettingsTab = "overview" | "history" | "configure";

const MEMORY_VIEW_BUTTON_ID = "memory-tab-";
const MEMORY_VIEWS = [
  { id: "history", labelKey: "settings.memory.tab.history", Icon: ClockIcon },
  { id: "configure", labelKey: "settings.memory.tab.configure", Icon: SlidersIcon },
] as const;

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
      <div className="memory-skeleton" style={{ height: 46, borderRadius: "var(--radius-control)", width: "100%" }} />
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "minmax(210px, 250px) minmax(0, 1fr)",
          gap: 14,
          minHeight: 300,
        }}
      >
        <div className="memory-skeleton" style={{ height: 300, borderRadius: "var(--radius-row)" }} />
        <div className="memory-skeleton" style={{ height: 300, borderRadius: "var(--radius-row)" }} />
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

  // The open view's button stays in the title row, so going back returns the focus to it.
  const handleBack = () => {
    document.getElementById(MEMORY_VIEW_BUTTON_ID + activeTab)?.focus();
    onSelectTab("overview");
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
          <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: "4px 12px" }}>
            <h1 style={{ ...text(20, INK, 600), textWrap: "balance", margin: 0 }}>
              {webT("settings.memory.title")}
            </h1>
            {status ? (
              <div role="group" aria-label={webT("settings.memory.tabsAria")} data-memory-tabs="" style={{ display: "flex", alignItems: "center", gap: 2 }}>
                {MEMORY_VIEWS.map(({ id, labelKey, Icon }) => {
                  const open = activeTab === id;
                  return (
                    <Button
                      key={id}
                      id={MEMORY_VIEW_BUTTON_ID + id}
                      variant="ghost"
                      size="compact"
                      className="sm:text-[max(12px,0.75rem)]"
                      aria-current={open ? "page" : undefined}
                      data-pressed={open ? "" : undefined}
                      data-memory-tab={id}
                      onClick={() => onSelectTab(id)}
                    >
                      <Icon size={14} />
                      <span>{webT(labelKey)}</span>
                    </Button>
                  );
                })}
              </div>
            ) : null}
          </div>
          <p style={{ ...text(13, MUTED), maxWidth: "65ch", margin: 0 }}>
            {webT("settings.memory.subtitle")}
          </p>
        </div>
        {status ? (
          <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap", flexShrink: 0, maxWidth: "100%" }}>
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
                  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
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
            borderRadius: "var(--radius-control)",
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
            ...CARD_SURFACE,
            padding: "20px 18px",
            display: "flex",
            flexDirection: "column",
            gap: 6,
          }}
        >
          <div style={text(14, INK, 600)}>{webT("settings.memory.unavailable")}</div>
          {feed.message && feed.message !== "Memory is not available on this host yet." ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}><HostErrorText message={feed.message} /></p>
          ) : null}
          {feed.retry ? <div style={{ marginTop: 6 }}><Button size="sm" variant="outline" data-memory-retry="" onClick={feed.retry}>{webT("settings.memory.retry")}</Button></div> : null}
        </section>
      ) : null}

      {status && activeTab !== "overview" ? (
        <SettingsSubpageBackButton pageLabel={webT("settings.memory.title")} dataAttr="memory" onBack={handleBack} />
      ) : null}
    </>
  );
}
