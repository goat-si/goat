import { beginNewThreadDraft } from "../newThreadDraft.ts";
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/settings.ts";
import "../i18n/groups/devices.ts";
import { localizeHostError } from "../i18n/hostErrors";
// Fleet workspace content + legacy FleetMode shell: Table, Routing, and Analysis tabs (plus optional Devices tab
// for legacy standalone mode) over the host's fleet feed with clean settings navigation.
import type { ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import * as P from "../paper/parts.tsx";
import { V1Boundary, V1FleetScreen } from "../surfaces.ts";
import type { UiState, UiStore } from "../ui-state/uiState.ts";
import { useFleetFeed } from "./useFleetFeed.ts";
import { useFleetControlSync } from "./fleetControlClient.ts";
import { IdentityAlertList, SECURITY_RED, commandMessage, identityAlerts, useMachineActions } from "./machineActions.tsx";
import { useClient, useHostSelector, useMachineInterest, useMachineOpenState } from "../host/HostProvider.tsx";
import { botRows } from "../host/store.ts";
import { useState } from "react";

import { SETTINGS_ACCOUNT_PATH } from "../settings/AccountSettingsPage.tsx";
import { MachinesSettingsMain, type MachinesSubpage } from "../settings/MachinesSettingsPage.tsx";
import { resolveLiveFleetHubCallbacks } from "./fleetControlClient.ts";
import { useWebT } from "../i18n/index.ts";
import { Button, INK, LINE, text } from "../providers/ui.tsx";
import { addMachineFleet, prefetchAddMachineDialog, useAddMachine } from "./useAddMachine.tsx";
import { FleetControlBand } from "./FleetControlBand.tsx";
import { FleetDevicesTab } from "./FleetDevicesTab.tsx";
import { TailscaleProxyRoutingSection } from "./TailscaleProxyRoutingSection.tsx";
import "../motion/microMotion.css";

export type FleetWorkspaceTab = "table" | "devices" | "routing" | "analysis";

export interface FleetWorkspaceContentProps {
  readonly tab: FleetWorkspaceTab;
  readonly onTab: (tab: FleetWorkspaceTab) => void;
  readonly onOpenAccount: () => void;
  readonly onOpenDevices: () => void;
  readonly onOpenMachineSettings: (machineId?: string, subpage?: MachinesSubpage) => void;
  readonly onNewThreadMachine: (machine: MachineRef) => void;
  readonly onOpenThread?: ((threadKey: string) => void) | undefined;
  readonly showDevicesTab?: boolean;
  readonly dataSettingsPage?: string;
}

/** Shared Fleet overview / topology / routing / analysis workspace rendered inside Settings > Fleet (and legacy FleetMode). */
export function FleetWorkspaceContent({
  tab,
  onTab,
  onOpenAccount,
  onOpenDevices,
  onOpenMachineSettings,
  onNewThreadMachine,
  onOpenThread,
  showDevicesTab = false,
  dataSettingsPage,
}: FleetWorkspaceContentProps) {
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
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
  const addMachine = useAddMachine({ fleet: addMachineFleet(machines, (nodeId) => onOpenMachineSettings(nodeId)) });

  // React Compiler keeps it while the alerts, open-machine error and action state are unchanged, so a snapshot tick does not
  // redraw the alert area.
  const alertsNode = (() => {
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
            onOpenSettings={(alert) => onOpenMachineSettings(alert.machine.nodeId)}
          />
        ) : null}
      </div>
    );
  })();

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
        onClick={onOpenDevices}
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
    <V1Boundary
      data-fleet-main=""
      data-goat-view-enter=""
      {...(dataSettingsPage ? { "data-settings-page": dataSettingsPage } : {})}
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
        overflow: "hidden",
      }}
    >
      <V1FleetScreen
        snapshot={fleetControl.snapshot}
        unavailable={feed.unavailable}
        live={feed.live}
        tab={tab}
        onTab={onTab}
        selectedMachineId={selected}
        onSelectMachine={setSelected}
        onOpenSettings={(machineId) => onOpenMachineSettings(machineId)}
        onOpenThread={onOpenThread}
        cards={cards}
        onNewThread={(machineId) => {
          const machine = machines.slice(1).find((m) => m.status.machine.nodeId === machineId)?.status.machine;
          if (machine) onNewThreadMachine(machine);
        }}
        controlPlane={fleetControl.controlPlane}
        onCordonMachine={fleetControl.onCordonMachine}
        onDrainMachine={fleetControl.onDrainMachine}
        onHideMachine={fleetControl.onHideMachine}
        fallbackNotices={fleetControl.fallbackNotices}
        decommissions={fleetControl.decommissions}
        onDecommission={fleetControl.onDecommission}
        onCompleteDrainMachine={fleetControl.onCompleteDrain}
        onRetryControlPlane={fleetControl.onRetryControlPlane}
        onOpenControlPlaneDetails={() => onOpenMachineSettings(undefined, "home")}
        alerts={alertsNode}
        controlBand={
          <FleetControlBand
            onOpenAccount={onOpenAccount}
            onOpenRouting={() => onTab("routing")}
          />
        }
        {...(showDevicesTab ? { devicesPanel: <FleetDevicesTab /> } : {})}
        routingPanel={<TailscaleProxyRoutingSection />}
        tableFooter={tableFooter}
        headerAction={addMachine.available ? <span data-fleet-add-machine="" onPointerEnter={() => void prefetchAddMachineDialog()} onFocus={() => void prefetchAddMachineDialog()}><Button onClick={addMachine.open}>{webT("fleet.add.open")}</Button></span> : null}
      />
      {addMachine.dialog}
    </V1Boundary>
  );
}

export function FleetMode(props: {
  readonly ui: UiState;
  readonly setUi: UiStore["set"];
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly onDismissOverlay?: (() => void) | undefined;
  readonly returnBanner?: {
    readonly targetId: string;
    readonly label: string;
    readonly onReturn: () => void;
    readonly onDismiss: () => void;
  } | null;
}) {
  const { ui, setUi, onDismissOverlay, returnBanner = null } = props;
  const client = useClient();
  const webT = useWebT();
  const [detailsState, setDetailsState] = useState<{ readonly open: boolean; readonly machineId: string | null; readonly subpage?: MachinesSubpage }>({
    open: false,
    machineId: null,
  });

  const openMachineDetails = (machineId?: string, subpage?: MachinesSubpage) => {
    onDismissOverlay?.();
    setDetailsState({ open: true, machineId: machineId ?? null, ...(subpage !== undefined ? { subpage } : {}) });
  };

  const main = detailsState.open ? (
    <div
      data-fleet-machine-details=""
      data-goat-view-enter=""
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}
    >
      <div
        style={{
          alignItems: "center",
          borderBottom: `1px solid ${LINE}`,
          display: "flex",
          gap: 12,
          padding: "12px 24px",
          flexShrink: 0,
        }}
      >
        <button
          type="button"
          data-fleet-back=""
          onClick={() => setDetailsState({ open: false, machineId: null })}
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
          <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <span>{webT("settings.fleet.backToFleet")}</span>
        </button>
        <span style={text(13, INK, 600)}>{webT("settings.fleet.machineDetailsTitle")}</span>
      </div>
      <div style={{ display: "flex", flex: "1 1 0%", minHeight: 0, minWidth: 0 }}>
        <MachinesSettingsMain
          machineId={detailsState.machineId}
          subpage={detailsState.subpage}
          onSetHome={resolveLiveFleetHubCallbacks()?.onSetHome}
          onStepDown={resolveLiveFleetHubCallbacks()?.onStepDown}
          onSetVoters={resolveLiveFleetHubCallbacks()?.onSetVoters}
          onSelect={(machineId) => setDetailsState({ open: true, machineId })}
          onSubpageChange={(subpage) => setDetailsState((prev) => ({ ...prev, subpage }))}
        />
      </div>
    </div>
  ) : (
    <FleetWorkspaceContent
      tab={ui.fleetTab ?? "table"}
      onTab={(tab) => setUi({ fleetTab: tab })}
      onOpenAccount={() => setUi({ mode: "settings", settingsPath: SETTINGS_ACCOUNT_PATH, settingsSearch: {} })}
      onOpenDevices={() => {
        setUi({ fleetTab: "devices" });
        onDismissOverlay?.();
      }}
      onOpenMachineSettings={openMachineDetails}
      onOpenThread={(threadId) => {
        const state = client.getSnapshot().state;
        const bot = botRows(state).find((r) => r.threadId === threadId);
        const card = state.cards[threadId];
        const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
        setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
        onDismissOverlay?.();
      }}
      onNewThreadMachine={(machine) => {
        beginNewThreadDraft({ intent: "explicit", machine });
        setUi({ mode: "threads", threadId: null });
        onDismissOverlay?.();
      }}
      showDevicesTab
    />
  );
  const returnBar = returnBanner ? (
    <div
      role="navigation"
      aria-label={webT("settings.nav.backTo", { target: returnBanner.label })}
      data-return-banner={returnBanner.targetId}
      style={{
        alignItems: "center",
        borderBottom: `1px solid ${LINE}`,
        display: "flex",
        gap: 6,
        padding: "8px 24px",
        flexShrink: 0,
      }}
    >
      <button
        type="button"
        data-return-banner-back=""
        onClick={returnBanner.onReturn}
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border-strong, #DADADA)",
          borderRadius: 8,
          cursor: "pointer",
          display: "inline-flex",
          gap: 6,
          padding: "4px 10px",
          ...text(12, INK, 500),
        }}
      >
        <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span>{webT("settings.nav.backTo", { target: returnBanner.label })}</span>
      </button>
      <button
        type="button"
        data-return-banner-dismiss=""
        aria-label={webT("botSidebar.returnDismiss")}
        onClick={returnBanner.onDismiss}
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border-strong, #DADADA)",
          borderRadius: 8,
          cursor: "pointer",
          display: "inline-flex",
          padding: "5px 7px",
          color: INK,
        }}
      >
        <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M6 6l12 12M18 6 6 18" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
      </button>
    </div>
  ) : null;
  return (
    <P.Frame
      top={props.top}
      rail={props.rail}
      sidebar={null}
      main={
        <div style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}>
          {returnBar}
          {main}
        </div>
      }
    />
  );
}
