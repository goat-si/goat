// Shared single-column (720px) Settings shell, segmented tabs, and drill-down sub-setting primitives (IA-RULE-03).
import type { CSSProperties, ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { SettingsArrowLeftSvg, SettingsChevronRightSvg } from "./settingsNavIcons.tsx";

export const SETTINGS_SINGLE_COLUMN_MAX_WIDTH = 720;
export const SETTINGS_MEMORY_EDITORIAL_MAX_WIDTH = 1040;

export function SettingsPageShell({
  dataPage,
  maxWidth = SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
  children,
}: {
  readonly dataPage: string;
  readonly maxWidth?: number;
  readonly children: ReactNode;
}) {
  return (
    <div
      data-settings-page={dataPage}
      data-settings-shell-width={String(maxWidth)}
      style={{
        // Top-aligned so a page taller than the window keeps its 48 px bottom padding under the last card (#4245: a
        // stretched column clipped its overflow at the window's edge, the bot delete confirmation sat on it).
        alignItems: "flex-start",
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        display: "flex",
        flex: "1 1 0%",
        justifyContent: "center",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 18,
          maxWidth,
          minHeight: "100%",
          padding: "28px 28px 48px",
          width: "100%",
        }}
      >
        {children}
      </div>
    </div>
  );
}

export function SettingsSubpageBackButton({
  pageLabel,
  onBack,
  dataAttr,
}: {
  readonly pageLabel: string;
  readonly onBack: () => void;
  readonly dataAttr?: string;
}) {
  const webT = useWebT();
  return (
    <div style={{ display: "flex", alignItems: "center" }}>
      <button
        type="button"
        data-settings-subpage-back={dataAttr ?? ""}
        onClick={onBack}
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border-strong, #DADADA)",
          borderRadius: 8,
          cursor: "pointer",
          display: "inline-flex",
          gap: 6,
          padding: "5px 10px",
          ...text(12, INK, 500),
        }}
      >
        <SettingsArrowLeftSvg size={13} />
        <span>{webT("settings.subpage.backTo", { page: pageLabel })}</span>
      </button>
    </div>
  );
}

export interface SettingsSegmentTabItem<T extends string> {
  readonly id: T;
  readonly label: string;
  readonly hidden?: boolean;
}

export function SettingsSegmentTabs<T extends string>({
  tabs,
  activeId,
  onSelect,
  ariaLabel,
  dataGroup,
}: {
  readonly tabs: ReadonlyArray<SettingsSegmentTabItem<T>>;
  readonly activeId: T;
  readonly onSelect: (id: T) => void;
  readonly ariaLabel: string;
  readonly dataGroup: string;
}) {
  const visibleTabs = tabs.filter((tab) => !tab.hidden);
  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      data-settings-tabs={dataGroup}
      style={{
        display: "inline-flex",
        alignItems: "center",
        alignSelf: "flex-start",
        flexWrap: "wrap",
        gap: 2,
        padding: 2,
        borderRadius: 8,
        backgroundColor: "var(--goat2-seg-track, #F3F3F3)",
        border: "1px solid var(--goat2-border, #ECECEC)",
      }}
    >
      {visibleTabs.map((tab) => {
        const active = tab.id === activeId;
        return (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={active}
            data-settings-tab={tab.id}
            onClick={() => onSelect(tab.id)}
            style={{
              backgroundColor: active ? "var(--goat2-seg-active, #FFFFFF)" : "transparent",
              border: active ? "1px solid var(--goat2-border, #ECECEC)" : "1px solid transparent",
              borderRadius: 6,
              cursor: "pointer",
              padding: "5px 12px",
              ...text(12, active ? INK : MUTED, active ? 600 : 500),
            }}
          >
            {tab.label}
          </button>
        );
      })}
    </div>
  );
}

export function SettingsDrilldownRow({
  leading,
  title,
  subtitle,
  trailing,
  onClick,
  first = false,
  dataAttr,
  ariaLabel,
}: {
  readonly leading?: ReactNode;
  readonly title: string;
  readonly subtitle?: ReactNode;
  readonly trailing?: ReactNode;
  readonly onClick: () => void;
  readonly first?: boolean;
  readonly dataAttr?: Record<string, string>;
  readonly ariaLabel?: string;
}) {
  const rowStyle: CSSProperties = {
    all: "unset",
    boxSizing: "border-box",
    alignItems: "center",
    borderTop: first ? undefined : `1px solid ${LINE}`,
    cursor: "pointer",
    display: "flex",
    gap: 12,
    justifyContent: "space-between",
    paddingBlock: 11,
    paddingInline: 4,
    width: "100%",
  };
  return (
    <button
      type="button"
      aria-label={ariaLabel ?? title}
      onClick={onClick}
      style={rowStyle}
      {...dataAttr}
    >
      <span style={{ alignItems: "center", display: "flex", flex: "1 1 0%", gap: 10, minWidth: 0 }}>
        {leading}
        <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0, textAlign: "left" }}>
          <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {title}
          </span>
          {subtitle ? (
            <span style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {subtitle}
            </span>
          ) : null}
        </span>
      </span>
      <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, gap: 8, color: FAINT }}>
        {trailing}
        <SettingsChevronRightSvg size={14} />
      </span>
    </button>
  );
}
