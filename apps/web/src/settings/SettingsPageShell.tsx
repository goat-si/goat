// Shared single-column (720px) Settings shell, segmented tabs, drill-down rows, and UX-STATE-01 skeletons (IA-RULE-03).
import { useRef, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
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
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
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

/** Calm structural loading skeleton for UX-STATE-01 Settings states (forwards data-* markers & keeps label accessible). */
export function SettingsSkeleton({
  label,
  rows = 3,
  compact = false,
  dataAttr,
}: {
  readonly label: string;
  readonly rows?: number;
  readonly compact?: boolean;
  readonly dataAttr?: Readonly<Record<string, string>>;
}) {
  const widths = ["58%", "74%", "46%", "66%"];
  return (
    <div
      role="status"
      aria-busy="true"
      aria-live="polite"
      data-settings-skeleton=""
      {...dataAttr}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: compact ? 8 : 10,
        padding: compact ? "8px 0" : "12px 14px",
        borderRadius: compact ? 0 : 10,
        backgroundColor: compact ? "transparent" : "var(--surface-well, var(--goat2-surface, #FFFFFF))",
        border: compact ? "none" : "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
      }}
    >
      <span style={text(12, MUTED)}>{label}</span>
      <div aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        {Array.from({ length: rows }, (_, idx) => (
          <div
            key={idx}
            data-settings-skeleton-bar=""
            style={{ height: idx === 0 ? 12 : 10, width: widths[idx % widths.length] }}
          />
        ))}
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
          backgroundColor: "var(--surface-bevel-inner, var(--goat2-surface, #FFFFFF))",
          border: "1px solid var(--border-bevel-inner, var(--goat2-border-strong, #DADADA))",
          borderRadius: 8,
          boxShadow: "inset 0 1px 0 var(--bevel-highlight, rgba(255,255,255,0.6)), 0 1px 2px var(--bevel-contact-shadow, rgba(0,0,0,0.03))",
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
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const hasActive = visibleTabs.some((tab) => tab.id === activeId);

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    if (isImeComposingEvent(event) || visibleTabs.length <= 1) return;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % visibleTabs.length;
    else if (event.key === "ArrowLeft") nextIndex = (index - 1 + visibleTabs.length) % visibleTabs.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = visibleTabs.length - 1;
    if (nextIndex === null) return;
    const nextTab = visibleTabs[nextIndex];
    if (!nextTab) return;
    event.preventDefault();
    tabRefs.current[nextIndex]?.focus();
    onSelect(nextTab.id);
  };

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
        backgroundColor: "var(--surface-bevel-outer, var(--goat2-seg-track, #F3F3F3))",
        border: "1px solid var(--border-bevel-outer, var(--goat2-border, #ECECEC))",
      }}
    >
      {visibleTabs.map((tab, index) => {
        const active = tab.id === activeId;
        const tabStop = active || (!hasActive && index === 0);
        return (
          <button
            key={tab.id}
            ref={(node) => {
              tabRefs.current[index] = node;
            }}
            type="button"
            role="tab"
            aria-selected={active}
            tabIndex={tabStop ? 0 : -1}
            data-settings-tab={tab.id}
            onKeyDown={(event) => handleKeyDown(event, index)}
            onClick={() => onSelect(tab.id)}
            style={{
              backgroundColor: active ? "var(--surface-bevel-inner, var(--goat2-seg-active, #FFFFFF))" : "transparent",
              border: active ? "1px solid var(--border-bevel-inner, var(--goat2-border, #ECECEC))" : "1px solid transparent",
              borderRadius: 6,
              boxShadow: active
                ? "inset 0 1px 0 var(--bevel-highlight, rgba(255,255,255,0.6)), 0 1px 2px var(--bevel-contact-shadow, rgba(0,0,0,0.04))"
                : "none",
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
    paddingInline: 8,
    width: "100%",
  };
  return (
    <button
      type="button"
      data-settings-drilldown-row=""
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
        <span data-settings-drilldown-chevron="" style={{ display: "inline-flex", alignItems: "center" }}>
          <SettingsChevronRightSvg size={14} />
        </span>
      </span>
    </button>
  );
}
