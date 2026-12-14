import { useSyncExternalStore } from "react";

import {
  penTransportLaunch,
  setPenTransportPreference,
  subscribePenTransportSwitch,
  type PenTransportLaunchState,
} from "../../connection/penTransportSwitch";
import { useGT } from "../../i18n/I18nProvider";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsStatusPill } from "./components/SettingsStatusPill";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

function getTransportSnapshot(): PenTransportLaunchState {
  return penTransportLaunch();
}

// Keep a stable object reference for useSyncExternalStore while the fields match.
let lastSnapshot: PenTransportLaunchState | null = null;
function getCachedTransportSnapshot(): PenTransportLaunchState {
  const next = getTransportSnapshot();
  if (
    lastSnapshot !== null &&
    lastSnapshot.active === next.active &&
    lastSnapshot.configured === next.configured &&
    lastSnapshot.effectiveBackend === next.effectiveBackend &&
    lastSnapshot.rolledBack === next.rolledBack &&
    lastSnapshot.rolledBackAtMs === next.rolledBackAtMs &&
    lastSnapshot.fellBackToGo === next.fellBackToGo &&
    lastSnapshot.restartRequired === next.restartRequired
  ) {
    return lastSnapshot;
  }
  lastSnapshot = next;
  return next;
}

/**
 * Temporary Stage 4 experimental rollout toggle for mobile Pen transport (`"go"` default,
 * `"rust"` opt-in with 2-crash auto-rollback). Mounted in Settings -> About GOAT 2.
 */
export function ExperimentalTransportSection() {
  const gt = useGT();
  const state = useSyncExternalStore(
    subscribePenTransportSwitch,
    getCachedTransportSnapshot,
    getCachedTransportSnapshot,
  );

  const rustConfigured = state.configured === "rust";

  const pillLabel = state.restartRequired
    ? gt("Restart required")
    : state.rolledBack
      ? gt("Rolled back")
      : state.effectiveBackend === "rust"
        ? gt("Rust")
        : gt("Go");

  const pillTone =
    state.restartRequired || state.effectiveBackend === "rust" ? "emphasis" : "neutral";

  const footer = state.restartRequired
    ? gt("Restart GOAT 2 to apply this transport change.")
    : state.rolledBack
      ? gt("Automatically switched back to Go after two failed starts.")
      : state.effectiveBackend === "rust"
        ? gt("Running Rust transport for this launch.")
        : gt("Running Go transport for this launch.");

  return (
    <SettingsSection
      title={gt("Experimental")}
      trailing={<SettingsStatusPill label={pillLabel} tone={pillTone} />}
      footer={footer}
    >
      <SettingsSwitchRow
        icon="bolt.horizontal.circle"
        label={gt("Rust Pen transport")}
        subtitle={gt(
          "Use the experimental Rust mobile transport for machine connections. Takes effect on the next launch and rolls back to Go automatically after two crashes.",
        )}
        value={rustConfigured}
        onValueChange={(enabled) => {
          setPenTransportPreference(enabled ? "rust" : "go");
        }}
      />
    </SettingsSection>
  );
}
