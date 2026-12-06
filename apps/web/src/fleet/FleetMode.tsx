import { localizeHostError } from "../i18n/hostErrors";
// Fleet mode (lane R-E, Paper M7): the rail's Machines button opens it; the Machines sidebar and the Fleet screen are
// v1-boundary surfaces over the host's fleet feed.
import type { ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { V1Boundary, V1FleetScreen, V1FleetSidebar, targetNewThreadMachine } from "@v1/surfaces";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { useFleetFeed } from "./useFleetFeed.ts";
import { useFleetControlSync } from "./fleetControlClient.ts";
import { IdentityAlertList, SECURITY_RED, commandMessage, identityAlerts, useMachineActions } from "./machineActions.tsx";
import { useClient, useMachineInterest, useMachineOpenState } from "../host/HostProvider.tsx";
import { useMemo, useState } from "react";

import { SETTINGS_ACCOUNT_PATH } from "../settings/AccountSettingsPage.tsx";
import { SETTINGS_MACHINES_PATH } from "../settings/MachinesSettingsPage.tsx";
import { useWebT } from "../i18n/index.ts";
import { Button } from "../providers/ui.tsx";
import { useAddMachine } from "./useAddMachine.tsx";
import { FleetControlBand } from "./FleetControlBand.tsx";
import { FleetDevicesTab } from "./FleetDevicesTab.tsx";
import { TailscaleProxyRoutingSection } from "./TailscaleProxyRoutingSection.tsx";

export function FleetMode(props: { readonly ui: UiState; readonly setUi: UiStore["set"]; readonly top: ReactNode; readonly rail: ReactNode; readonly sidebarOpen?: boolean; readonly wrapSidebar?: (content: ReactNode) => ReactNode; readonly onDismissOverlay?: (() => void) | undefined }) {
  const { ui, setUi, onDismissOverlay } = props;
  const effectiveSidebarOpen = props.sidebarOpen ?? ui.sidebarOpen;
  const client = useClient();
  const feed = useFleetFeed();
  const fleetControl = useFleetControlSync(feed.snapshot, feed.live);
  const [selected, setSelected] = useState<string | null>(null);
  const machines = feed.snapshot?.machines ?? [];
  const alerts = identityAlerts(feed.snapshot);
  const selectedRemoteMachine =
    selected === null
      ? null
      : (machines.slice(1).find((m) => m.status.machine.nodeId === selected && m.status.enabled !== false && !alerts.some((a) => a.machine.nodeId === selected))?.status.machine ?? null);
  useMachineInterest(selectedRemoteMachine, "focus", { open: true });
  const openState = useMachineOpenState(selectedRemoteMachine?.nodeId ?? null);
  const actions = useMachineActions();
  const webT = useWebT();
  const addMachine = useAddMachine();
  // Kept while the alerts, open-machine error and action state are unchanged, so a snapshot tick does not redraw the alert area.
  const alertsNode = useMemo(() => {
    const openErrorMessage =
      selectedRemoteMachine !== null && openState.status === "error"
        ? commandMessage({ type: "command_result", reqId: "", ok: false, error: openState.error })
        : null;
    if (alerts.length === 0 && openErrorMessage === null) return null;
    return (
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        {openErrorMessage !== null && selectedRemoteMachine !== null ? (
          <div
            role="alert"
            data-fleet-open-error={selectedRemoteMachine.nodeId}
            style={{
              alignItems: "center",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              borderRadius: 12,
              boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
              boxSizing: "border-box",
              display: "flex",
              gap: 10,
              justifyContent: "space-between",
              paddingBlock: 10,
              paddingInline: 14,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <div aria-hidden style={{ backgroundColor: SECURITY_RED, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }} />
              <span style={{ color: "var(--goat2-ink, #0D0D0D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px" }}>
                {webT("fleet.openError", { name: selectedRemoteMachine.name, error: localizeHostError(openErrorMessage) })}
              </span>
            </div>
            <button
              type="button"
              data-fleet-open-retry={selectedRemoteMachine.nodeId}
              onClick={() => {
                void client.openMachine(selectedRemoteMachine);
              }}
              style={{
                all: "unset",
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                borderRadius: 8,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                boxSizing: "border-box",
                color: "var(--goat2-ink, #0D0D0D)",
                cursor: "pointer",
                display: "flex",
                flexShrink: 0,
                fontFamily: '"SF Pro", system-ui, sans-serif',
                fontSize: 12,
                fontWeight: 500,
                height: 28,
                lineHeight: "16px",
                paddingInline: 10,
              }}
            >
              {webT("status.action.retry")}
            </button>
          </div>
        ) : null}
        {alerts.length > 0 ? (
          <IdentityAlertList
            alerts={alerts}
            actions={actions}
            onOpenSettings={(alert) => setUi({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: { machine: alert.machine.nodeId } })}
          />
        ) : null}
      </div>
    );
  }, [alerts, actions, client, openState, selectedRemoteMachine, setUi, webT]);
  // Settings configures, the rail operates (Paper rule board): a row's "Settings…" opens that machine's page.
  const openSettings = (machineId?: string) => {
    onDismissOverlay?.();
    setUi({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: machineId === undefined ? {} : { machine: machineId } });
  };
  const selectMachine = (machineId: string | null) => {
    setSelected(machineId);
    if (ui.fleetTab === "devices" || ui.fleetTab === "routing") {
      setUi({ fleetTab: "table" });
    }
    onDismissOverlay?.();
  };
  const openDevicesTab = () => {
    setUi({ fleetTab: "devices" });
    onDismissOverlay?.();
  };
  const rawSidebar = effectiveSidebarOpen
    ? <V1Boundary data-fleet-sidebar="" style={{ display: "flex", height: "100%", width: "100%", minWidth: 0 }}>
      <V1FleetSidebar
        snapshot={feed.snapshot}
        live={feed.live}
        unavailable={feed.unavailable}
        selectedMachineId={selected}
        onSelectMachine={selectMachine}
        onOpenSettings={() => openSettings()}
        onOpenDevices={openDevicesTab}
        devicesActive={ui.fleetTab === "devices"}
      />
    </V1Boundary>
    : null;
  const sidebar = rawSidebar && props.wrapSidebar ? props.wrapSidebar(rawSidebar) : rawSidebar;
  const tableFooter = (
    <div
      data-fleet-devices-footer=""
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        flexWrap: "wrap",
        gap: 10,
        padding: "10px 14px",
        borderRadius: 10,
        border: "1px solid var(--goat2-border, #ECECEC)",
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
      }}
    >
      <span style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
        {webT("fleet.devices.tableFooterSummary")}
      </span>
      <button
        type="button"
        data-fleet-manage-devices=""
        onClick={openDevicesTab}
        style={{
          background: "none",
          border: "none",
          padding: "4px 6px",
          minHeight: 28,
          color: "var(--goat2-ink, #0D0D0D)",
          fontFamily: '"SF Pro", system-ui, sans-serif',
          fontSize: 12,
          fontWeight: 500,
          textDecoration: "underline",
          cursor: "pointer",
        }}
      >
        {webT("fleet.devices.manageInDevices")}
      </button>
    </div>
  );
  return (
    <P.Frame top={props.top} rail={props.rail} sidebar={sidebar}
      main={<V1Boundary data-fleet-main="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}>
        <V1FleetScreen snapshot={fleetControl.snapshot} unavailable={feed.unavailable} live={feed.live}
          tab={ui.fleetTab ?? "table"} onTab={(tab) => setUi({ fleetTab: tab })}
          selectedMachineId={selected} onSelectMachine={setSelected} onOpenSettings={(machineId) => openSettings(machineId)}
          onNewThread={(machineId) => { const machine = machines.slice(1).find((m) => m.status.machine.nodeId === machineId)?.status.machine; if (machine) { targetNewThreadMachine(machine); setUi({ mode: "threads", threadId: null }); onDismissOverlay?.(); } }}
          controlPlane={fleetControl.controlPlane}
          onCordonMachine={fleetControl.onCordonMachine}
          onDrainMachine={fleetControl.onDrainMachine}
          onRetryControlPlane={fleetControl.onRetryControlPlane}
          onOpenControlPlaneDetails={() => openSettings()}
          alerts={alertsNode}
          controlBand={
            <FleetControlBand
              onOpenAccount={() => setUi({ mode: "settings", settingsPath: SETTINGS_ACCOUNT_PATH, settingsSearch: {} })}
              onOpenRouting={() => setUi({ fleetTab: "routing" })}
            />
          }
          devicesPanel={<FleetDevicesTab />}
          routingPanel={<TailscaleProxyRoutingSection />}
          tableFooter={tableFooter}
          headerAction={addMachine.available ? <span data-fleet-add-machine=""><Button onClick={addMachine.open}>{webT("fleet.add.open")}</Button></span> : null} />
        {addMachine.dialog}
      </V1Boundary>} />
  );
}
