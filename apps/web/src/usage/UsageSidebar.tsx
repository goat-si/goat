// Unified Left Sidebar for UsageMode: matches SettingsNav / BotSidebar / ThreadSidebar seamless
// --surface-shell geometry (zero right border, --goat2-sidebar-width resizable) and FE-COLOR-RESTRAINT-01.
import type { CSSProperties, ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { HintTooltip } from "../HintTooltip.tsx";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { useWebT } from "../i18n/index.ts";
import type {
  FleetMachineSummary,
  FleetProviderSidebarItem,
  UsageProviderKind,
} from "./fleetAccountQuota.ts";
import type { UsageScopeTab } from "./usageScopeContext.tsx";
import "./usageSidebar.css";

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

function DashedCircleGlyph() {
  return (
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M10.1 2.18a9.93 9.93 0 0 1 3.8 0" />
      <path d="M17.6 3.71a9.95 9.95 0 0 1 2.69 2.7" />
      <path d="M21.82 10.1a9.93 9.93 0 0 1 0 3.8" />
      <path d="M20.29 17.6a9.95 9.95 0 0 1-2.7 2.69" />
      <path d="M13.9 21.82a9.94 9.94 0 0 1-3.8 0" />
      <path d="M6.4 20.29a9.95 9.95 0 0 1-2.69-2.7" />
      <path d="M2.18 13.9a9.93 9.93 0 0 1 0-3.8" />
      <path d="M3.71 6.4a9.95 9.95 0 0 1 2.7-2.69" />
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
  title,
  link = false,
}: {
  readonly active: boolean;
  readonly icon: ReactNode;
  readonly label: string;
  readonly trailing?: ReactNode;
  readonly onClick: () => void;
  readonly dataAttr: Record<string, string>;
  readonly title?: string;
  /** Opens another page instead of toggling a filter (no pressed state). */
  readonly link?: boolean;
}) {
  return (
    <HintTooltip label={title} describe side="right">
      <button
        type="button"
        className="us-sb-row"
        data-active={active ? "true" : "false"}
        {...(link ? {} : { "aria-pressed": active })}
        onClick={onClick}
        {...dataAttr}
      >
        <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, width: 15, justifyContent: "center" }}>
          {icon}
        </span>
        <span style={rowTextStyle(active)}>{label}</span>
        {trailing !== undefined ? <span style={COUNT_STYLE}>{trailing}</span> : null}
      </button>
    </HintTooltip>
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
  // A provider no machine has set up (not installed, signed out or failing everywhere) has nothing to show here; they
  // share one "Not set up" row that opens Providers. A selected one stays so the filter can be cleared.
  const listedProviders = providers.filter(
    (item) => item.accountCount > 0 || item.setUp || item.kind === selectedProvider,
  );
  const notSetUp = providers.filter((item) => !listedProviders.includes(item));

  return (
    <nav
      aria-label={t("usage.sidebar.ariaLabel")}
      data-sidebar=""
      data-usage-sidebar=""
      style={{
        alignSelf: "stretch",
        backgroundColor: "var(--surface-sidebar)",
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
          {listedProviders.map((item) => {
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
          {notSetUp.length > 0 ? (
            <SidebarRow
              active={false}
              icon={<DashedCircleGlyph />}
              label={t("usage.sidebar.notSetUp")}
              trailing={String(notSetUp.length)}
              title={t("usage.sidebar.notSetUpTitle", { names: notSetUp.map((item) => item.label).join(", ") })}
              onClick={onOpenProviderSettings}
              link
              dataAttr={{ "data-usage-nav-not-set-up": notSetUp.map((item) => item.kind).join(" ") }}
            />
          ) : null}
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
          className="us-sb-footer-btn"
          data-usage-configure-providers=""
          onClick={onOpenProviderSettings}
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
