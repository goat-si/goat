// Settings › Fleet: first-class Fleet overview, topology, Tailscale proxy routing, and activity analysis inside Settings.
// Reuses FleetWorkspaceContent without leaving Settings or duplicating topbar/rail chrome.
import type { MachineRef } from "@goat2/contracts-rs";
import { FleetWorkspaceContent } from "../fleet/FleetMode.tsx";
import type { MachinesSubpage } from "./MachinesSettingsPage.tsx";
import { SETTINGS_FLEET_PATH, type FleetSettingsTab } from "./SettingsMode.tsx";

export { SETTINGS_FLEET_PATH };

export interface FleetSettingsMainProps {
  readonly tab: FleetSettingsTab;
  readonly onSelectTab: (tab: FleetSettingsTab) => void;
  readonly onOpenAccount: () => void;
  readonly onOpenDevices: () => void;
  readonly onOpenMachineSettings: (machineId?: string, subpage?: MachinesSubpage) => void;
  readonly onNewThreadMachine: (machine: MachineRef) => void;
}

export function FleetSettingsMain({
  tab,
  onSelectTab,
  onOpenAccount,
  onOpenDevices,
  onOpenMachineSettings,
  onNewThreadMachine,
}: FleetSettingsMainProps) {
  return (
    <FleetWorkspaceContent
      tab={tab}
      onTab={(next) => {
        if (next === "devices") {
          onOpenDevices();
          return;
        }
        onSelectTab(next);
      }}
      onOpenAccount={onOpenAccount}
      onOpenDevices={onOpenDevices}
      onOpenMachineSettings={onOpenMachineSettings}
      onNewThreadMachine={onNewThreadMachine}
      showDevicesTab={false}
      dataSettingsPage="fleet"
    />
  );
}
