// Fleet voter and standby roster with demote-to-standby and odd-quorum voter selection (#6394).
import { useState } from "react";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import {
  canStepDownWebHub,
  evaluateFleetVoterPlan,
  evaluateWebHubCandidate,
  summarizeFleetHub,
  type VoterPlanDisabledReason,
} from "@goat2/client";
import type {
  FleetVoterMutationOptions,
  FleetVoterMutationResult,
} from "../../fleet/fleetControlClient.ts";
import { fleetMachineState } from "../../fleet/machineState.ts";
import { localizeHostError } from "../../i18n/hostErrors";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import {
  HubBadge,
  HubConfirmPanel,
  hubDisabledReasonText,
  type SetHomeHandler,
  type StepDownHandler,
} from "./HubRoleControls.tsx";
import { MachineAvailabilityBadge } from "./MachineAvailabilityBadge.tsx";
import { INK, Laptop, MUTED, mText } from "./MachineControls.tsx";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export type SetVotersHandler = (
  voterNodeIds: ReadonlyArray<string>,
  options?: FleetVoterMutationOptions,
) => void | FleetVoterMutationResult | Promise<void | FleetVoterMutationResult>;

function voterPlanReasonText(reason: VoterPlanDisabledReason | null, webT: WebTranslate): string | null {
  switch (reason) {
    case "invalid_voter_count":
      return webT("settings.machines.home.voterDisabledCount");
    case "home_must_vote":
      return webT("settings.machines.home.voterDisabledHome");
    case "voter_offline":
    case "voter_switched_off":
    case "voter_outdated":
    case "voter_low_disk":
      return webT("settings.machines.home.voterDisabledOffline");
    case "quorum_lost":
      return webT("settings.machines.hub.disabledQuorumLost");
    case "no_leader":
      return webT("settings.machines.hub.disabledNoLeader");
    case "control_plane_superseded":
      return webT("settings.machines.hub.disabledSuperseded");
    case "control_plane_failed":
      return webT("settings.machines.hub.disabledControlPlaneFailed");
    case "reconnecting":
      return webT("settings.machines.status.reconnecting");
    case "control_plane_disabled":
      return webT("settings.machines.hub.disabledControlPlane");
    case "host_controls_unavailable":
      return webT("settings.machines.hub.disabledControlsUnavailable");
    case "no_changes":
    case null:
      return null;
  }
}

export function HubVoterSection({
  snapshot,
  live,
  homeName,
  homeNodeId,
  voterCount,
  onSetHome,
  onStepDown,
  onSetVoters,
  busy,
  actionError,
  actionNotice,
  pendingHomeNodeId,
  onStartSetHome,
  onConfirmSetHome,
  onCancelSetHome,
  onStepDownClick,
  onVotersSubmit,
}: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly homeName: string | null;
  readonly homeNodeId: string | null;
  readonly voterCount: number;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onStepDown?: StepDownHandler | undefined;
  readonly onSetVoters?: SetVotersHandler | undefined;
  readonly busy: boolean;
  readonly actionError: string | null;
  readonly actionNotice: string | null;
  readonly pendingHomeNodeId: string | null;
  readonly onStartSetHome: (nodeId: string, machine: FleetMachine | null, oneClick: boolean, mode: "initial" | "switch" | "takeover") => void;
  readonly onConfirmSetHome: (machine: FleetMachine, mode: "initial" | "switch" | "takeover") => void;
  readonly onCancelSetHome: () => void;
  readonly onStepDownClick: () => void;
  readonly onVotersSubmit: (voterNodeIds: ReadonlyArray<string>, confirmShrink: boolean) => Promise<boolean>;
}) {
  const webT = useWebT();
  const [demoteConfirmOpen, setDemoteConfirmOpen] = useState(false);
  const [editingVoters, setEditingVoters] = useState(false);
  const [selectedVoters, setSelectedVoters] = useState<ReadonlyArray<string>>([]);

  const machines = snapshot?.machines ?? [];
  const overview = summarizeFleetHub(snapshot, live);
  const activeVoters = overview.voterNodeIds;
  const standbyLearners = overview.learnerNodeIds;
  const byId = new Map(machines.map((m) => [m.status.machine.nodeId, m]));

  const rowOf = (nodeId: string) => {
    const matched = byId.get(nodeId) ?? null;
    return {
      nodeId,
      name: matched?.status.machine.name ?? (homeNodeId !== null && nodeId === homeNodeId && homeName ? homeName : nodeId),
      isHome: nodeId === overview.hubNodeId,
      machine: matched,
    };
  };

  const voterRows = activeVoters.map(rowOf);
  const standbyRows = standbyLearners.map(rowOf);
  const allMemberIds = [...activeVoters, ...standbyLearners];
  const quorumHealthy =
    live &&
    overview.controlPlanePresent &&
    overview.controlPlaneState === "healthy" &&
    snapshot?.controlPlane?.raftServiceHealthy !== false &&
    !overview.quorumLost &&
    !overview.noLeader &&
    !overview.superseded;

  const canQuickDemoteToHome =
    overview.hubNodeId !== null &&
    activeVoters.length === 3 &&
    evaluateFleetVoterPlan({
      snapshot,
      live,
      desiredVoterIds: [overview.hubNodeId],
      hostControlsAvailable: onSetVoters !== undefined,
    }).valid;
  const canEditVoters =
    onSetVoters !== undefined && quorumHealthy && allMemberIds.length >= 3;

  const nonHomeVoterNames = voterRows
    .filter((r) => !r.isHome)
    .map((r) => r.name)
    .join(", ");

  const editPlan = editingVoters
    ? evaluateFleetVoterPlan({
        snapshot,
        live,
        desiredVoterIds: selectedVoters,
        hostControlsAvailable: onSetVoters !== undefined,
      })
    : null;
  const editReason = editPlan ? voterPlanReasonText(editPlan.disabledReason, webT) : null;

  const toggleDraftVoter = (nodeId: string) => {
    if (nodeId === overview.hubNodeId) return;
    setSelectedVoters((prev) =>
      prev.includes(nodeId) ? prev.filter((id) => id !== nodeId) : [...prev, nodeId],
    );
  };

  const openEditor = () => {
    onCancelSetHome();
    setDemoteConfirmOpen(false);
    setSelectedVoters([...activeVoters]);
    setEditingVoters(true);
  };

  const handleConfirmDemoteToHome = async () => {
    if (overview.hubNodeId === null || busy) return;
    const ok = await onVotersSubmit([overview.hubNodeId], true);
    if (ok) setDemoteConfirmOpen(false);
  };

  const handleSaveEditedVoters = async () => {
    if (editPlan === null || !editPlan.valid || busy) return;
    const ok = await onVotersSubmit(selectedVoters, editPlan.isShrink);
    if (ok) setEditingVoters(false);
  };

  return (
    <section
      aria-label={webT("settings.machines.home.votersTitle")}
      data-home-voter-controls=""
      style={{ display: "flex", flexDirection: "column", gap: 10 }}
    >
      <div style={{ alignItems: "center", display: "flex", gap: 12, justifyContent: "space-between", flexWrap: "wrap" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.home.votersTitle")}</div>
          <div style={{ ...mText(12, 16, MUTED), fontVariantNumeric: "tabular-nums" }}>
            {voterCount === 1
              ? webT("settings.machines.home.votersSubtitleOne")
              : webT("settings.machines.home.votersSubtitle", { count: voterCount })}
          </div>
        </div>
        {canEditVoters && !editingVoters ? (
          <button
            type="button"
            data-home-voter-edit=""
            disabled={busy}
            onClick={openEditor}
            style={{
              all: "unset",
              borderRadius: 8,
              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              cursor: busy ? "default" : "pointer",
              height: 28,
              opacity: busy ? 0.5 : 1,
              paddingInline: 10,
              ...mText(12, 16, INK, 500),
            }}
          >
            {webT("settings.machines.home.editVoters")}
          </button>
        ) : null}
      </div>

      <div
        style={{
          borderRadius: 12,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          display: "flex",
          flexDirection: "column",
          overflow: "clip",
        }}
      >
        {voterRows.map((entry, index) => {
          const isOnline = entry.machine?.status.state === "online";
          const switchedOff = entry.machine != null && fleetMachineState(entry.machine.status) === "switched_off";
          const evaluation =
            entry.machine !== null
              ? evaluateWebHubCandidate({
                  machine: entry.machine,
                  snapshot,
                  live,
                  hostControlsAvailable: onSetHome !== undefined,
                })
              : null;
          const canSetHome = !entry.isHome && evaluation !== null && evaluation.canSetAsHub && !busy;
          const canStepDown =
            entry.isHome &&
            !busy &&
            canStepDownWebHub({
              machine: entry.machine,
              snapshot,
              live,
              stepDownAvailable: onStepDown !== undefined,
            });
          const disabledNote =
            !entry.isHome && evaluation !== null && !evaluation.canSetAsHub && evaluation.disabledReason !== "host_controls_unavailable"
              ? hubDisabledReasonText(evaluation.disabledReason, webT)
              : null;

          return (
            <div
              key={entry.nodeId}
              data-home-voter-row={entry.nodeId}
              style={{
                borderBottom: index === voterRows.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                display: "flex",
                flexDirection: "column",
                gap: 10,
                paddingBlock: 12,
                paddingInline: 14,
              }}
            >
              <div style={{ alignItems: "center", display: "flex", gap: 12, flexWrap: "wrap" }}>
                {editingVoters ? (
                  <input
                    type="checkbox"
                    data-home-voter-checkbox={entry.nodeId}
                    checked={selectedVoters.includes(entry.nodeId)}
                    disabled={entry.isHome || busy}
                    aria-label={entry.name}
                    onChange={() => toggleDraftVoter(entry.nodeId)}
                  />
                ) : null}
                <Laptop size={16} />
                <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                  <div style={{ alignItems: "center", display: "flex", gap: 8, flexWrap: "wrap" }}>
                    <span style={mText(13, 18, INK, 500)}>{entry.name}</span>
                    {entry.isHome ? (
                      <HubBadge compact />
                    ) : (
                      <span
                        style={{
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          borderRadius: 6,
                          paddingBlock: 1,
                          paddingInline: 7,
                          ...mText(12, 16, MUTED, 500),
                        }}
                      >
                        {webT("settings.machines.home.voterBadge")}
                      </span>
                    )}
                    <MachineAvailabilityBadge availability={entry.machine?.sample?.availability} />
                  </div>
                  <div style={mText(12, 16, MUTED)}>
                    {entry.machine === null
                      ? entry.nodeId
                      : switchedOff || entry.machine.status.state === "goat_off"
                        ? webT("settings.machines.status.switchedOff")
                        : isOnline
                          ? webT("settings.machines.status.online")
                          : webT("settings.machines.status.offline")}
                    {disabledNote !== null ? ` · ${disabledNote}` : ""}
                  </div>
                </div>
                {!editingVoters && entry.isHome && !overview.coordinated ? (
                  <button
                    type="button"
                    disabled={!canStepDown}
                    onClick={onStepDownClick}
                    style={{
                      all: "unset",
                      borderRadius: 8,
                      boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                      cursor: canStepDown ? "pointer" : "default",
                      height: 28,
                      opacity: canStepDown ? 1 : 0.45,
                      paddingInline: 10,
                      ...mText(12, 16, MUTED, 500),
                    }}
                  >
                    {webT("settings.machines.home.stepDown")}
                  </button>
                ) : null}
                {!editingVoters && !entry.isHome && canQuickDemoteToHome ? (
                  <button
                    type="button"
                    data-home-voter-demote={entry.nodeId}
                    disabled={busy}
                    onClick={() => {
                      onCancelSetHome();
                      setDemoteConfirmOpen(true);
                    }}
                    style={{
                      all: "unset",
                      borderRadius: 8,
                      boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                      cursor: busy ? "default" : "pointer",
                      height: 28,
                      opacity: busy ? 0.45 : 1,
                      paddingInline: 10,
                      ...mText(12, 16, MUTED, 500),
                    }}
                  >
                    {webT("settings.machines.home.demoteToStandby")}
                  </button>
                ) : null}
                {!editingVoters && !entry.isHome ? (
                  <button
                    type="button"
                    disabled={!canSetHome}
                    onClick={() => {
                      if (evaluation !== null) {
                        onStartSetHome(entry.nodeId, entry.machine, evaluation.oneClickSwitch, evaluation.mode);
                      }
                    }}
                    style={{
                      all: "unset",
                      borderRadius: 8,
                      boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                      cursor: canSetHome ? "pointer" : "default",
                      height: 28,
                      opacity: canSetHome ? 1 : 0.45,
                      paddingInline: 10,
                      ...mText(12, 16, INK, 500),
                    }}
                  >
                    {webT("settings.machines.home.setAsHome")}
                  </button>
                ) : null}
              </div>

              {pendingHomeNodeId === entry.nodeId && entry.machine !== null && evaluation?.canSetAsHub && !evaluation.oneClickSwitch ? (
                <HubConfirmPanel
                  machine={entry.machine}
                  evaluation={evaluation}
                  busy={busy}
                  error={actionError}
                  onConfirm={() => {
                    if (entry.machine !== null) onConfirmSetHome(entry.machine, evaluation.mode);
                  }}
                  onCancel={onCancelSetHome}
                />
              ) : null}
            </div>
          );
        })}
      </div>

      {demoteConfirmOpen && overview.hubNodeId !== null ? (
        <div
          role="region"
          data-home-voter-demote-confirm=""
          style={{
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            borderRadius: 10,
            boxShadow: "var(--goat2-border-strong, #D8D8D8) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            gap: 10,
            padding: 14,
          }}
        >
          <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.home.demoteConfirmTitle")}</div>
          <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>
            {webT("settings.machines.home.demoteConfirmBody", {
              home: overview.hubName ?? overview.hubNodeId,
              others: nonHomeVoterNames,
            })}
          </p>
          <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <button
              type="button"
              disabled={busy}
              onClick={() => setDemoteConfirmOpen(false)}
              style={{
                all: "unset",
                borderRadius: 8,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                cursor: busy ? "default" : "pointer",
                height: 30,
                paddingInline: 12,
                ...mText(12, 16, INK, 500),
              }}
            >
              {webT("settings.machines.hub.cancel")}
            </button>
            <button
              type="button"
              data-home-voter-demote-submit=""
              disabled={busy}
              onClick={() => void handleConfirmDemoteToHome()}
              style={{
                all: "unset",
                backgroundColor: INK,
                borderRadius: 8,
                cursor: busy ? "default" : "pointer",
                height: 30,
                opacity: busy ? 0.6 : 1,
                paddingInline: 12,
                ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
              }}
            >
              {webT("settings.machines.home.demoteConfirmAction", {
                home: overview.hubName ?? overview.hubNodeId,
              })}
            </button>
          </div>
        </div>
      ) : null}

      {standbyRows.length > 0 ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.home.standbyTitle")}</div>
            <div style={mText(12, 16, MUTED)}>{webT("settings.machines.home.standbySubtitle")}</div>
          </div>
          <div
            style={{
              borderRadius: 12,
              boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
              display: "flex",
              flexDirection: "column",
              overflow: "clip",
            }}
          >
            {standbyRows.map((entry, index) => {
              const isOnline = entry.machine?.status.state === "online";
              const switchedOff = entry.machine != null && fleetMachineState(entry.machine.status) === "switched_off";
              return (
                <div
                  key={entry.nodeId}
                  data-home-standby-row={entry.nodeId}
                  style={{
                    alignItems: "center",
                    borderBottom: index === standbyRows.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                    display: "flex",
                    gap: 12,
                    paddingBlock: 12,
                    paddingInline: 14,
                  }}
                >
                  {editingVoters ? (
                    <input
                      type="checkbox"
                      data-home-voter-checkbox={entry.nodeId}
                      checked={selectedVoters.includes(entry.nodeId)}
                      disabled={busy}
                      aria-label={entry.name}
                      onChange={() => toggleDraftVoter(entry.nodeId)}
                    />
                  ) : null}
                  <Laptop size={16} />
                  <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <div style={{ alignItems: "center", display: "flex", gap: 8, flexWrap: "wrap" }}>
                      <span style={mText(13, 18, INK, 500)}>{entry.name}</span>
                      <span
                        style={{
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          borderRadius: 6,
                          paddingBlock: 1,
                          paddingInline: 7,
                          ...mText(12, 16, MUTED, 500),
                        }}
                      >
                        {webT("settings.machines.home.standbyBadge")}
                      </span>
                      <MachineAvailabilityBadge availability={entry.machine?.sample?.availability} />
                    </div>
                    <div style={mText(12, 16, MUTED)}>
                      {entry.machine === null
                        ? entry.nodeId
                        : switchedOff || entry.machine.status.state === "goat_off"
                          ? webT("settings.machines.status.switchedOff")
                          : isOnline
                            ? webT("settings.machines.status.online")
                            : webT("settings.machines.status.offline")}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      {editingVoters ? (
        <div
          data-home-voter-editor-bar=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 10,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            gap: 8,
            padding: 12,
          }}
        >
          <div style={mText(12, 16, MUTED)}>{webT("settings.machines.home.votersOddHint")}</div>
          {editPlan && editPlan.sleepProneVoterIds.length > 0 ? (
            <div data-home-voter-sleep-warning="" style={mText(12, 16, INK, 500)}>
              {webT("settings.machines.home.votersSleepWarning")}
            </div>
          ) : null}
          {editReason !== null ? <div style={mText(12, 16, MUTED)}>{editReason}</div> : null}
          <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <button
              type="button"
              disabled={busy}
              onClick={() => setEditingVoters(false)}
              style={{
                all: "unset",
                borderRadius: 8,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                cursor: busy ? "default" : "pointer",
                height: 30,
                paddingInline: 12,
                ...mText(12, 16, INK, 500),
              }}
            >
              {webT("settings.machines.hub.cancel")}
            </button>
            <button
              type="button"
              data-home-voter-save=""
              disabled={busy || !editPlan?.valid}
              onClick={() => void handleSaveEditedVoters()}
              style={{
                all: "unset",
                backgroundColor: INK,
                borderRadius: 8,
                cursor: busy || !editPlan?.valid ? "default" : "pointer",
                height: 30,
                opacity: busy || !editPlan?.valid ? 0.45 : 1,
                paddingInline: 12,
                ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
              }}
            >
              {webT("settings.machines.home.saveVoters")}
            </button>
          </div>
        </div>
      ) : null}

      {actionError !== null && pendingHomeNodeId === null ? (
        <div role="alert" style={mText(12, 16, MUTED)}>
          {localizeHostError(actionError)}
        </div>
      ) : null}
      {actionNotice !== null ? (
        <div role="status" data-home-action-notice="" style={mText(12, 16, MUTED)}>
          {actionNotice}
        </div>
      ) : null}
    </section>
  );
}
