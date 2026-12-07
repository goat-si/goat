// Unified Left Sidebar for UsageMode: matches SettingsNav / BotSidebar / ThreadSidebar seamless
// --surface-shell geometry (zero right border, --goat2-sidebar-width resizable) and FE-COLOR-RESTRAINT-01.
import type { CSSProperties, ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { useWebT } from "../i18n/index.ts";
import type {
  FleetMachineSummary,
  FleetProviderSidebarItem,
  UsageProviderKind,
} from "./fleetAccountQuota.ts";
import type { UsageScopeTab } from "./usageScopeContext.tsx";

export interface UsageSidebarProps {
  readonly tab: UsageScopeTab;
  readonly onTabChange: (tab: UsageScopeTab) => void;
  readonly providers: ReadonlyArray<FleetProviderSidebarItem>;
  readonly selectedProvider: UsageProviderKind | null;
  readonly onSelectProvider: (provider: UsageProviderKind | null) => void;
  readonly machines: ReadonlyArray<FleetMachineSummary>;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (nodeId: string | null) => void;
  readonly onOpenProviderSettings: () => void;
}

const SECTION_LABEL_STYLE: CSSProperties = {
  paddingBottom: 3,
  paddingInline: 8,
  paddingTop: 10,
  ...text(12, FAINT, 500),
  lineHeight: "15px",
};

function rowStyle(active: boolean): CSSProperties {
  return {
    all: "unset",
    boxSizing: "border-box",
    alignItems: "center",
    border: active
      ? "1px solid var(--border-bevel-inner, var(--goat2-border, #ECECEC))"
      : "1px solid transparent",
    borderRadius: 8,
    display: "flex",
    flexShrink: 0,
    gap: 9,
    height: 29,
    paddingInline: 8,
    cursor: "pointer",
    width: "100%",
    color: active ? INK : MUTED,
    ...(active
      ? {
          backgroundColor: "var(--goat2-row-selected, #EAEAEA)",
          boxShadow:
            "inset 0 1px 0 var(--bevel-highlight, rgba(255,255,255,0.6)), 0 1px 2px var(--bevel-contact-shadow, rgba(0,0,0,0.03))",
        }
      : {}),
  };
}

function rowTextStyle(active: boolean): CSSProperties {
  return {
    flex: 1,
    minWidth: 0,
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "nowrap",
    fontFamily: '"SF Pro", system-ui, sans-serif',
    fontSize: 13,
    lineHeight: "16px",
    color: active ? INK : "var(--goat2-ink-secondary, #3C3C3C)",
    ...(active ? { fontWeight: 500 } : {}),
  };
}

const COUNT_STYLE: CSSProperties = {
  flexShrink: 0,
  fontFamily: '"SF Pro", system-ui, sans-serif',
  fontSize: 11,
  lineHeight: "14px",
  fontVariantNumeric: "tabular-nums",
  color: FAINT,
};

function GaugeGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M12 14l4-4" />
      <path d="M3.34 19a10 10 0 1 1 17.32 0" />
    </svg>
  );
}

function BarsGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M5 20v-6" />
      <path d="M12 20V4" />
      <path d="M19 20v-10" />
    </svg>
  );
}

function LayersGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="m12 3 9 4.5-9 4.5-9-4.5L12 3Z" />
      <path d="m3 12 9 4.5 9-4.5" />
      <path d="m3 16.5 9 4.5 9-4.5" />
    </svg>
  );
}

function FleetGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <rect x="3" y="4" width="18" height="6" rx="1.5" />
      <rect x="3" y="14" width="18" height="6" rx="1.5" />
      <path d="M7 7h.01M7 17h.01" />
    </svg>
  );
}

function ChevronRightGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="m9 18 6-6-6-6" />
    </svg>
  );
}

function SidebarRow({
  active,
  icon,
  label,
  trailing,
  onClick,
  dataAttr,
}: {
  readonly active: boolean;
  readonly icon: ReactNode;
  readonly label: string;
  readonly trailing?: ReactNode;
  readonly onClick: () => void;
  readonly dataAttr: Record<string, string>;
}) {
  return (
    <button
      type="button"
      aria-pressed={active}
      onClick={onClick}
      style={rowStyle(active)}
      {...dataAttr}
    >
      <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, width: 15, justifyContent: "center" }}>
        {icon}
      </span>
      <span style={rowTextStyle(active)}>{label}</span>
      {trailing !== undefined ? <span style={COUNT_STYLE}>{trailing}</span> : null}
    </button>
  );
}

export function UsageSidebar({
  tab,
  onTabChange,
  providers,
  selectedProvider,
  onSelectProvider,
  machines,
  selectedMachineId,
  onSelectMachine,
  onOpenProviderSettings,
}: UsageSidebarProps) {
  const t = useWebT();
  const totalAccounts = providers.reduce((sum, item) => sum + item.accountCount, 0);

  return (
    <nav
      aria-label={t("usage.sidebar.ariaLabel")}
      data-sidebar=""
      data-usage-sidebar=""
      style={{
        alignSelf: "stretch",
        backgroundColor: "var(--surface-shell)",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        minHeight: 0,
        paddingBottom: 8,
        paddingInline: 8,
        paddingTop: 6,
        width: "100%",
      }}
    >
      <div
        style={{
          display: "flex",
          flex: 1,
          flexDirection: "column",
          gap: 2,
          minHeight: 0,
          overflowY: "auto",
        }}
      >
        {/* View Section */}
        <div role="group" aria-label={t("usage.sidebar.viewSection")} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          <div style={{ ...SECTION_LABEL_STYLE, paddingTop: 4 }}>
            {t("usage.sidebar.viewSection")}
          </div>
          <SidebarRow
            active={tab === "remaining"}
            icon={<GaugeGlyph />}
            label={t("usage.header.remaining")}
            onClick={() => onTabChange("remaining")}
            dataAttr={{ "data-usage-nav-view": "remaining" }}
          />
          <SidebarRow
            active={tab === "tokens"}
            icon={<BarsGlyph />}
            label={t("usage.header.tokensCost")}
            onClick={() => onTabChange("tokens")}
            dataAttr={{ "data-usage-nav-view": "tokens" }}
          />
        </div>

        {/* Providers Section */}
        <div role="group" aria-label={t("usage.sidebar.providersSection")} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          <div style={SECTION_LABEL_STYLE}>
            {t("usage.sidebar.providersSection")}
          </div>
          <SidebarRow
            active={selectedProvider === null}
            icon={<LayersGlyph />}
            label={t("usage.header.allProviders")}
            trailing={totalAccounts > 0 ? String(totalAccounts) : undefined}
            onClick={() => onSelectProvider(null)}
            dataAttr={{ "data-usage-nav-provider": "all" }}
          />
          {providers.map((item) => {
            const active = selectedProvider === item.kind;
            return (
              <SidebarRow
                key={item.kind}
                active={active}
                icon={<ProviderGlyph driver={item.driver} size={15} />}
                label={item.label}
                trailing={item.accountCount > 0 ? String(item.accountCount) : undefined}
                onClick={() => onSelectProvider(active ? null : item.kind)}
                dataAttr={{ "data-usage-nav-provider": item.kind }}
              />
            );
          })}
        </div>

        {/* Fleet Scope Section */}
        <div role="group" aria-label={t("usage.sidebar.fleetSection")} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          <div style={SECTION_LABEL_STYLE}>
            {t("usage.sidebar.fleetSection")}
          </div>
          <SidebarRow
            active={selectedMachineId === null}
            icon={<FleetGlyph />}
            label={t("usage.sidebar.allMachines", { count: machines.length })}
            onClick={() => onSelectMachine(null)}
            dataAttr={{ "data-usage-nav-machine": "all" }}
          />
          {machines.map((machine) => {
            const active = selectedMachineId === machine.nodeId;
            const statusDotColor = machine.online
              ? "var(--goat2-status-ok, #10A37F)"
              : "var(--goat2-faint, #8F8F8F)";
            const trailingLabel = !machine.online
              ? t("usage.sidebar.offline")
              : machine.feedStatus === "loading"
                ? "…"
                : machine.signedInAccountCount > 0
                  ? String(machine.signedInAccountCount)
                  : "0";
            return (
              <SidebarRow
                key={machine.nodeId}
                active={active}
                icon={
                  <span
                    aria-hidden="true"
                    data-usage-machine-dot={machine.online ? "online" : "offline"}
                    style={{
                      backgroundColor: statusDotColor,
                      borderRadius: 999,
                      display: "inline-block",
                      flexShrink: 0,
                      height: 7,
                      width: 7,
                    }}
                  />
                }
                label={machine.name}
                trailing={trailingLabel}
                onClick={() => onSelectMachine(machine.nodeId)}
                dataAttr={{ "data-usage-nav-machine": machine.nodeId }}
              />
            );
          })}
        </div>
      </div>

      {/* Bottom link: Configure in Providers › */}
      <div
        style={{
          borderTop: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
          flexShrink: 0,
          marginTop: 6,
          paddingTop: 6,
        }}
      >
        <button
          type="button"
          data-usage-configure-providers=""
          onClick={onOpenProviderSettings}
          style={{
            all: "unset",
            boxSizing: "border-box",
            alignItems: "center",
            borderRadius: 8,
            color: MUTED,
            cursor: "pointer",
            display: "flex",
            gap: 6,
            height: 29,
            justifyContent: "space-between",
            paddingInline: 8,
            width: "100%",
          }}
        >
          <span
            style={{
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              fontFamily: '"SF Pro", system-ui, sans-serif',
              fontSize: 12,
              fontWeight: 500,
              lineHeight: "16px",
              color: MUTED,
            }}
          >
            {t("usage.sidebar.configureProviders")}
          </span>
          <ChevronRightGlyph />
        </button>
      </div>
    </nav>
  );
}
