// Settings › Devices (first-class page in System): physical iOS & Android devices, simulators/emulators,
// live preview & agent device access (DeviceSettingsScreen), plus paired mobile devices & QR pairing (DevicesSection).
// Device config belongs to the host this app is connected to, so the page edits that machine; another machine picked
// in the scope selector gets a notice until device settings reach other machines.
import { Suspense, useEffect, useState, type CSSProperties } from "react";
import type { Project } from "@goat2/contracts-rs";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { DeviceSettingsScreen, V1Boundary, type V1DeviceSettingsTarget } from "../surfaces.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { DevicesSection } from "./DevicesSection.tsx";
import { PhoneUseSetupDialog } from "./setup/PhoneUseSetupDialog.tsx";
import { SETTINGS_DEVICES_PATH } from "./SettingsMode.tsx";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH, SettingsSkeleton } from "./SettingsPageShell.tsx";
import { useSettingsMachineScope, type ResolvedSettingsMachineScope } from "./settingsScope.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";

export { SETTINGS_DEVICES_PATH };

const PAIRED_SECTION_STYLE: CSSProperties = {
  borderTop: "1px solid var(--goat2-border, #ECECEC)",
  display: "flex",
  flexDirection: "column",
  gap: 8,
  paddingTop: 16,
};

const PAIRED_HEADING_STYLE: CSSProperties = {
  color: "var(--goat2-ink, #0D0D0D)",
  fontFamily: 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Inter", system-ui, sans-serif)',
  fontSize: 15,
  fontWeight: 600,
  margin: 0,
};

const PAIRED_UNAVAILABLE_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
  color: "var(--goat2-muted, #5D5D5D)",
  fontFamily: 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Inter", system-ui, sans-serif)',
  fontSize: 13,
  padding: 16,
};

const TOP_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  minHeight: 30,
  padding: "5px 11px",
  borderRadius: 8,
  border: "1px solid var(--border-bevel-inner, var(--goat2-input-border, #DFDFDF))",
  backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
  color: "var(--fg-primary, var(--goat2-ink, #0D0D0D))",
  fontFamily: "var(--font-sans, system-ui, sans-serif)",
  fontSize: 12,
  fontWeight: 500,
  cursor: "pointer",
};

/** The machine the page edits for the scope selector's choice (no scope context = this machine). */
export function deviceSettingsTarget(scope: ResolvedSettingsMachineScope | null): V1DeviceSettingsTarget {
  if (scope === null) return { kind: "local" };
  switch (scope.kind) {
    case "loading":
      return { kind: "loading" };
    case "unavailable":
      return { kind: "unavailable", message: scope.message };
    case "environment":
      return scope.isLocal ? { kind: "local" } : { kind: "remote", label: scope.label, machine: scope.remoteMachine };
    case "all":
      // Not offered on this page (SETTINGS_SINGLE_ENVIRONMENT_PATHS); the connected host is the one it can edit.
      return { kind: "local" };
  }
}

function useProjectTitles(): Readonly<Record<string, string>> {
  const client = useOptionalHostClient();
  const [projects, setProjects] = useState<ReadonlyArray<Project>>([]);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to the host's projects feed for override row names
  useEffect(() => (client ? client.watchProjects((feed) => setProjects(feed.projects)) : undefined), [client]);
  return Object.fromEntries(projects.map((project) => [project.id, project.title]));
}

export function DevicesSettingsMain({ onOpenFleetControlCenter }: { readonly onOpenFleetControlCenter?: (() => void) | undefined } = {}) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const target = deviceSettingsTarget(useSettingsMachineScope()?.scope ?? null);
  const projectTitles = useProjectTitles();
  const [phoneSetupOpen, setPhoneSetupOpen] = useState(false);
  useSettingsV1Location(SETTINGS_DEVICES_PATH);
  const canSetUpPhone = client !== null && target.kind === "local";
  const pairedDevicesSlot =
    client && target.kind === "local" ? (
      <section
        aria-label={webT("fleet.devices.pairedSectionTitle")}
        data-fleet-paired-phones=""
        style={PAIRED_SECTION_STYLE}
      >
        <h2 style={PAIRED_HEADING_STYLE}>{webT("fleet.devices.pairedSectionTitle")}</h2>
        <DevicesSection
          unavailable={
            <div style={PAIRED_UNAVAILABLE_STYLE}>
              {webT("fleet.devices.pairedUnavailable")}
            </div>
          }
        />
      </section>
    ) : null;
  return (
    <V1Boundary
      data-settings-page="devices"
      style={{ backgroundColor: "var(--surface-well, var(--background))", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}
    >
      <header
        id="phone-use-overview"
        tabIndex={-1}
        style={{
          boxSizing: "border-box",
          marginInline: "auto",
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          width: "100%",
          padding: "24px 28px 0",
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 16,
          flexWrap: "wrap",
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 260px" }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.section.phoneDevices")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "60ch" }}>
            {webT("settings.devices.overviewSubtitle")}
          </p>
        </div>
        {onOpenFleetControlCenter || canSetUpPhone ? (
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
            {canSetUpPhone ? (
              <button type="button" data-open-phone-setup="" onClick={() => setPhoneSetupOpen(true)} style={TOP_BUTTON_STYLE}>
                {webT("settings.devices.phoneSetup.open")}
              </button>
            ) : null}
            {onOpenFleetControlCenter ? (
              <button type="button" data-open-fleet-control-center="" onClick={onOpenFleetControlCenter} style={TOP_BUTTON_STYLE}>
                {webT("fleet.openControlCenter")}
              </button>
            ) : null}
          </div>
        ) : null}
      </header>
      {client && canSetUpPhone ? (
        <PhoneUseSetupDialog open={phoneSetupOpen} onClose={() => setPhoneSetupOpen(false)} client={client} />
      ) : null}
      {/* The screen is its own lazy chunk inside this lazy page: its own boundary and marker, so the page's marker
          (committed before the screen's chunk) cannot re-arm a reload for a screen chunk that keeps failing. */}
      <LazyRouteBoundary route="settings-devices-screen">
        <Suspense
          fallback={
            <div style={{ boxSizing: "border-box", marginInline: "auto", maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH, padding: "20px 28px 0", width: "100%" }}>
              <SettingsSkeleton label={webT("settings.devices.loading")} rows={3} />
            </div>
          }
        >
          <DeviceSettingsScreen target={target} projectTitles={projectTitles} afterDevicesSlot={pairedDevicesSlot} />
          <LazyRouteLoaded route="settings-devices-screen" />
        </Suspense>
      </LazyRouteBoundary>
    </V1Boundary>
  );
}
