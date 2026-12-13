// Unified Fleet -> Devices tab (#260 Section 2): composes Physical iOS & Android Devices + Agent Device Access
// (shared DeviceSettingsScreen) and Paired Mobile Devices (shared DevicesSection) without duplicating logic.
import { Suspense, useEffect, useLayoutEffect, useState, type CSSProperties } from "react";
import type { Project } from "@goat2/contracts-rs";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { DeviceSettingsScreen, setV1Location, V1Boundary } from "../surfaces.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { DevicesSection } from "../settings/DevicesSection.tsx";
import { SETTINGS_DEVICES_PATH, SETTINGS_PROVIDERS_PATH } from "../settings/SettingsMode.tsx";
import "../motion/microMotion.css";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";

const PLANNED_BOX: CSSProperties = {
  backgroundColor: SURFACE,
  border: `1px solid ${BORDER}`,
  borderRadius: 12,
  padding: 16,
  fontFamily: FONT,
  fontSize: 13,
  color: MUTED,
};

function useProjectTitles(): Readonly<Record<string, string>> {
  const client = useOptionalHostClient();
  const [projects, setProjects] = useState<ReadonlyArray<Project>>([]);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to the host's projects feed for device override row names
  useEffect(() => (client ? client.watchProjects((feed) => setProjects(feed.projects)) : undefined), [client]);
  return Object.fromEntries(projects.map((project) => [project.id, project.title]));
}

export function FleetDevicesTab() {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const projectTitles = useProjectTitles();

  // Keep lifted v1 SettingsPageLead aligned with Devices (matching DevicesSettingsPage.tsx:45-49).
  // oxlint-disable-next-line goat/react-effect-budget -- sync lifted v1 router location for SettingsPageLead inside Fleet Devices tab
  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_DEVICES_PATH });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, []);

  return (
    <div data-fleet-devices-tab="" style={{ display: "flex", flexDirection: "column", gap: 20, width: "100%" }}>
      {/* Section 1: Physical iOS & Android Devices + Simulators + Agent Device Access */}
      <section aria-label={tr("fleet.devices.physicalSectionTitle")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <V1Boundary style={{ backgroundColor: "var(--background)", display: "flex", flexDirection: "column", width: "100%" }}>
          {/* Its own boundary and marker: the Fleet route's marker commits before this lazy screen (DevicesSettingsPage.tsx). */}
          <LazyRouteBoundary route="fleet-devices-screen">
            <Suspense
              fallback={
                <div
                  role="status"
                  aria-busy="true"
                  data-fleet-devices-loading=""
                  style={{ display: "flex", flexDirection: "column", gap: 12, paddingBlock: 12 }}
                >
                  <span style={{ fontFamily: FONT, fontSize: 13, color: MUTED }}>
                    {tr("settings.deviceSettings.scanningPhysical")}
                  </span>
                  <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                    <span className="goat2-skeleton-bar" style={{ borderRadius: 10, height: 52, width: "100%" }} />
                    <span className="goat2-skeleton-bar" style={{ borderRadius: 10, height: 52, width: "100%" }} />
                  </div>
                </div>
              }
            >
              <DeviceSettingsScreen target={{ kind: "local" }} projectTitles={projectTitles} />
              <LazyRouteLoaded route="fleet-devices-screen" />
            </Suspense>
          </LazyRouteBoundary>
        </V1Boundary>
      </section>

      {/* Section 2: Paired Mobile Devices (Pen QR pairing + capacity + revoke) */}
      {client ? (
        <section
          aria-label={tr("fleet.devices.pairedSectionTitle")}
          data-fleet-paired-phones=""
          style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 12, borderTop: `1px solid ${BORDER}` }}
        >
          <h2 style={{ margin: 0, fontFamily: FONT, fontSize: 15, fontWeight: 600, color: INK }}>
            {tr("fleet.devices.pairedSectionTitle")}
          </h2>
          <DevicesSection
            unavailable={
              <div style={PLANNED_BOX}>
                {tr("fleet.devices.pairedUnavailable")}
              </div>
            }
          />
        </section>
      ) : null}
    </div>
  );
}
