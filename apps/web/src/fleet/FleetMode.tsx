// Fleet mode (lane R-E, Paper M7): the rail's Machines button opens it; the Machines sidebar and the Fleet screen are
// v1-boundary surfaces over the host's fleet feed.
import type { ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { V1Boundary } from "@v1/surfaces";
import { V1FleetScreen, V1FleetSidebar } from "@v1/surfaces/fleet";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { useFleetFeed } from "./useFleetFeed.ts";
import { IdentityAlertList, identityAlerts, useMachineActions } from "./machineActions.tsx";
import { useMachineInterest } from "../host/HostProvider.tsx";
import { useMemo, useState } from "react";

import { SETTINGS_MACHINES_PATH } from "../settings/SettingsMode.tsx";

export function FleetMode(props: { readonly ui: UiState; readonly setUi: UiStore["set"]; readonly top: ReactNode; readonly rail: ReactNode; readonly sidebarOpen?: boolean; readonly wrapSidebar?: (content: ReactNode) => ReactNode; readonly onDismissOverlay?: (() => void) | undefined }) {
  const { ui, setUi, onDismissOverlay } = props;
  const effectiveSidebarOpen = props.sidebarOpen ?? ui.sidebarOpen;
  const feed = useFleetFeed();
  const [selected, setSelected] = useState<string | null>(null);
  const machines = feed.snapshot?.machines ?? [];
  const selectedRemoteMachine =
    selected === null
      ? null
      : (machines.slice(1).find((m) => m.status.machine.nodeId === selected)?.status.machine ?? null);
  useMachineInterest(selectedRemoteMachine, "focus", { open: true });
  const actions = useMachineActions();
  const alerts = identityAlerts(feed.snapshot);
  // Kept while the alerts and the action state are unchanged, so a snapshot tick does not redraw the alert area.
  const alertsNode = useMemo(() => (alerts.length === 0 ? null
    : <IdentityAlertList alerts={alerts} actions={actions}
      onOpenSettings={(alert) => setUi({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: { machine: alert.machine.nodeId } })} />),
  [alerts, actions, setUi]);
  // Settings configures, the rail operates (Paper rule board): a row's "Settings…" opens that machine's page.
  const openSettings = (machineId?: string) => {
    onDismissOverlay?.();
    setUi({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: machineId === undefined ? {} : { machine: machineId } });
  };
  const selectMachine = (machineId: string | null) => {
    setSelected(machineId);
    onDismissOverlay?.();
  };
  const rawSidebar = effectiveSidebarOpen
    ? <V1Boundary data-fleet-sidebar="" style={{ display: "flex", height: "100%", width: "100%", minWidth: 0 }}>
      <V1FleetSidebar snapshot={feed.snapshot} live={feed.live} unavailable={feed.unavailable} selectedMachineId={selected} onSelectMachine={selectMachine} onOpenSettings={() => openSettings()} />
    </V1Boundary>
    : null;
  const sidebar = rawSidebar && props.wrapSidebar ? props.wrapSidebar(rawSidebar) : rawSidebar;
  return (
    <P.Frame top={props.top} rail={props.rail} sidebar={sidebar}
      main={<V1Boundary data-fleet-main="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, height: "100%" }}>
        <V1FleetScreen snapshot={feed.snapshot} unavailable={feed.unavailable} live={feed.live}
          tab={ui.fleetTab ?? "table"} onTab={(tab) => setUi({ fleetTab: tab })}
          selectedMachineId={selected} onSelectMachine={setSelected} onOpenSettings={(machineId) => openSettings(machineId)}
          alerts={alertsNode} />
      </V1Boundary>} />
  );
}
