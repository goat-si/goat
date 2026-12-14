// Hub role, coordinated switches, legacy handoffs and confirmed offline recovery.
import { useState } from "react";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import {
  canStepDownWebHub,
  evaluateWebHubCandidate,
  summarizeFleetHub,
  type HubDisabledReason,
  type WebHubCandidateEvaluation,
} from "@goat2/client";
import type { FleetHubMutationOptions, FleetHubMutationResult } from "../../fleet/fleetControlClient.ts";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { localizeHostError } from "../../i18n/hostErrors";
import { SECURITY_RED } from "../../fleet/machineActions.tsx";
import { FAINT, INK, MUTED, NEEDS_YOU, mText } from "./MachineControls.tsx";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export type SetHomeHandler = (
  machine: FleetMachine,
  options?: FleetHubMutationOptions,
) => void | FleetHubMutationResult | Promise<void | FleetHubMutationResult>;

export type StepDownHandler = (
  targetNodeId?: string,
) => void | FleetHubMutationResult | Promise<void | FleetHubMutationResult>;

/** Monochrome Hub badge (FE-COLOR-RESTRAINT-01). */
export function HubBadge({ compact = false }: { readonly compact?: boolean }) {
  const webT = useWebT();
  return (
    <span
      data-machine-hub-badge=""
      style={{
        alignItems: "center",
        backgroundColor: INK,
        borderRadius: 999,
        display: "inline-flex",
        flexShrink: 0,
        paddingBlock: compact ? 1 : 2,
        paddingInline: compact ? 6 : 8,
        ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 600),
      }}
    >
      {webT("settings.machines.hub.badge")}
    </span>
  );
}

/** Human-readable inline explanation when "Set as Hub" is disabled for a machine. */
export function hubDisabledReasonText(reason: HubDisabledReason | null, webT: WebTranslate): string | null {
  switch (reason) {
    case "offline":
      return webT("settings.machines.hub.disabledOffline");
    case "switched_off":
      return webT("settings.machines.hub.disabledSwitchedOff");
    case "outdated":
      return webT("settings.machines.hub.disabledOutdated");
    case "low_disk":
      return webT("settings.machines.hub.disabledLowDisk");
    case "not_a_voter":
      return webT("settings.machines.hub.disabledNotVoter");
    case "not_ready":
      return webT("outbox.waitingForHost");
    case "control_plane_disabled":
      return webT("settings.machines.hub.disabledControlPlane");
    case "control_plane_superseded":
      return webT("settings.machines.hub.disabledSuperseded");
    case "quorum_lost":
      return webT("settings.machines.hub.disabledQuorumLost");
    case "no_leader":
      return webT("settings.machines.hub.disabledNoLeader");
    case "control_plane_failed":
      return webT("settings.machines.hub.disabledControlPlaneFailed");
    case "reconnecting":
      return webT("settings.machines.status.reconnecting");
    case "host_controls_unavailable":
      return webT("settings.machines.hub.disabledControlsUnavailable");
    case "already_hub":
    case "single_machine":
    case null:
      return null;
  }
}

function formatOutcomeNotice(
  result: void | FleetHubMutationResult,
  targetName: string,
  webT: WebTranslate,
): string {
  if (result && result.handoverPending) {
    return webT("settings.machines.hub.resultHandoverPending", { name: targetName });
  }
  return webT("settings.machines.hub.resultSuccess", { name: targetName });
}

/** Inline confirmation sheet for Set as Hub / Switch Hub / Offline Takeover (zero browser window.confirm). */
export function HubConfirmPanel({
  machine,
  evaluation,
  busy,
  error,
  onConfirm,
  onCancel,
}: {
  readonly machine: FleetMachine;
  readonly evaluation: WebHubCandidateEvaluation;
  readonly busy: boolean;
  readonly error: string | null;
  readonly onConfirm: () => void;
  readonly onCancel: () => void;
}) {
  const webT = useWebT();
  const targetName = machine.status.machine.name;
  const currentName = evaluation.currentHubName ?? webT("settings.machines.hub.currentFallback");

  const title =
    evaluation.mode === "takeover"
      ? webT("settings.machines.hub.confirmTakeoverTitle", { name: targetName })
      : evaluation.mode === "switch"
        ? webT("settings.machines.hub.confirmSwitchTitle", { name: targetName })
        : webT("settings.machines.hub.confirmInitialTitle", { name: targetName });

  const body =
    evaluation.mode === "takeover"
      ? webT("settings.machines.hub.confirmTakeoverBody", { current: currentName, target: targetName })
      : evaluation.mode === "switch"
        ? evaluation.currentHubActiveThreads > 0
          ? webT("settings.machines.hub.confirmSwitchThreadsBody", {
              current: currentName,
              target: targetName,
              count: evaluation.currentHubActiveThreads,
            })
          : webT("settings.machines.hub.confirmSwitchBody", { current: currentName, target: targetName })
        : webT("settings.machines.hub.confirmInitialBody", { target: targetName });

  const confirmLabel =
    evaluation.mode === "takeover"
      ? webT("settings.machines.hub.confirmTakeoverAction")
      : webT("settings.machines.hub.confirmAction");

  return (
    <div
      role="region"
      aria-label={title}
      data-hub-confirm-panel={evaluation.mode}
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
      <div style={mText(13, 18, INK, 600)}>{title}</div>
      <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>{body}</p>

      {evaluation.sleepProne ? (
        <div
          data-hub-sleep-warning=""
          role="note"
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 8,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            paddingBlock: 8,
            paddingInline: 10,
            ...mText(12, 17, INK, 500),
          }}
        >
          {webT("settings.machines.hub.sleepProneWarning")}
        </div>
      ) : null}

      {evaluation.warnings.includes("disk_elevated") ? (
        <div data-hub-disk-warning="" style={mText(12, 16, MUTED)}>
          {webT("settings.machines.hub.diskElevatedWarning")}
        </div>
      ) : null}

      {evaluation.warnings.includes("relay_only_path") ? (
        <div data-hub-relay-warning="" style={mText(12, 16, MUTED)}>
          {webT("settings.machines.hub.relayPathWarning")}
        </div>
      ) : null}

      {error !== null ? (
        <div role="alert" data-hub-confirm-error="" style={mText(12, 16, SECURITY_RED)}>
          {localizeHostError(error)}
        </div>
      ) : null}

      <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <button
          type="button"
          data-hub-confirm-cancel=""
          disabled={busy}
          onClick={onCancel}
          style={{
            all: "unset",
            alignItems: "center",
            borderRadius: 8,
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            cursor: busy ? "default" : "pointer",
            display: "inline-flex",
            height: 30,
            opacity: busy ? 0.5 : 1,
            paddingInline: 12,
            ...mText(12, 16, INK, 500),
          }}
        >
          {webT("settings.machines.hub.cancel")}
        </button>
        <button
          type="button"
          data-hub-confirm-submit=""
          disabled={busy}
          onClick={onConfirm}
          style={{
            all: "unset",
            alignItems: "center",
            backgroundColor: INK,
            borderRadius: 8,
            boxSizing: "border-box",
            cursor: busy ? "default" : "pointer",
            display: "inline-flex",
            height: 30,
            opacity: busy ? 0.6 : 1,
            paddingInline: 12,
            ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
          }}
        >
          {busy ? webT("settings.machines.hub.applying") : confirmLabel}
        </button>
      </div>
    </div>
  );
}

/**
 * Honest alert banner for offline Hub, quorum loss, no leader, or superseded split-brain lineage.
 * Offers confirmed takeover when quorum is still alive and an eligible online voter exists.
 */
export function HubRecoveryBanner({
  snapshot,
  live,
  onSetHome,
  onOpenHomeSubpage,
}: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onOpenHomeSubpage?: (() => void) | undefined;
}) {
  const webT = useWebT();
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const overview = summarizeFleetHub(snapshot, live);
  const machines = snapshot?.machines ?? [];

  if (!live || overview.singleMachineQuiet) return null;

  const isSuperseded = overview.superseded;
  const isQuorumLost = overview.quorumLost || overview.noLeader;
  const isHubOffline =
    !isSuperseded &&
    !isQuorumLost &&
    overview.hubNodeId !== null &&
    !overview.hubOnline &&
    machines.length >= 2;

  if (!isSuperseded && !isQuorumLost && !isHubOffline) return null;

  // Prefer an always-on eligible online voter (local machine first if eligible, else first desktop/server).
  const candidates = machines
    .map((m) => ({
      machine: m,
      evaluation: evaluateWebHubCandidate({
        machine: m,
        snapshot,
        live,
        hostControlsAvailable: onSetHome !== undefined,
      }),
    }))
    .filter((entry) => entry.evaluation.canSetAsHub && entry.evaluation.mode === "takeover")
    .sort((a, b) => Number(a.evaluation.sleepProne) - Number(b.evaluation.sleepProne));

  const recommended = candidates[0] ?? null;

  const headline = isSuperseded
    ? webT("settings.machines.hub.supersededTitle")
    : isQuorumLost
      ? webT("settings.machines.hub.quorumLostTitle")
      : webT("settings.machines.hub.offlineBannerTitle", {
          name: overview.hubName ?? webT("settings.machines.hub.currentFallback"),
        });

  const detail = isSuperseded
    ? webT("settings.machines.hub.supersededDetail")
    : isQuorumLost
      ? webT("settings.machines.hub.quorumLostDetail")
      : recommended !== null
        ? webT("settings.machines.hub.offlineBannerDetailWithCandidate", {
            candidate: recommended.machine.status.machine.name,
          })
        : webT("settings.machines.hub.offlineBannerDetailNoCandidate");

  const handleConfirmTakeover = async () => {
    if (recommended === null || onSetHome === undefined || busy) return;
    setBusy(true);
    setError(null);
    try {
      const res = await onSetHome(recommended.machine, { confirmTakeover: true });
      setConfirmOpen(false);
      if (!overview.coordinated) {
        setNotice(formatOutcomeNotice(res, recommended.machine.status.machine.name, webT));
      }
      setBusy(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <section
      role="alert"
      data-hub-recovery-banner={isSuperseded ? "superseded" : isQuorumLost ? "quorum_lost" : "hub_offline"}
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: 12,
        boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
        display: "flex",
        flexDirection: "column",
        gap: 10,
        padding: 14,
      }}
    >
      <div style={{ alignItems: "center", display: "flex", gap: 10, justifyContent: "space-between", flexWrap: "wrap" }}>
        <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <span
              aria-hidden="true"
              style={{
                backgroundColor: isSuperseded ? SECURITY_RED : NEEDS_YOU,
                borderRadius: 999,
                flexShrink: 0,
                height: 7,
                width: 7,
              }}
            />
            <span style={mText(13, 18, INK, 600)}>{headline}</span>
          </div>
          <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>{detail}</p>
        </div>

        <div style={{ alignItems: "center", display: "flex", gap: 8, flexShrink: 0 }}>
          {isHubOffline && recommended !== null && !confirmOpen ? (
            <button
              type="button"
              data-hub-takeover-cta=""
              onClick={() => {
                setError(null);
                setConfirmOpen(true);
              }}
              style={{
                all: "unset",
                alignItems: "center",
                backgroundColor: INK,
                borderRadius: 8,
                boxSizing: "border-box",
                cursor: "pointer",
                display: "inline-flex",
                height: 30,
                paddingInline: 12,
                ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
              }}
            >
              {webT("settings.machines.hub.takeoverCta", { name: recommended.machine.status.machine.name })}
            </button>
          ) : null}
          {onOpenHomeSubpage !== undefined ? (
            <button
              type="button"
              data-hub-recovery-open-home=""
              onClick={onOpenHomeSubpage}
              style={{
                all: "unset",
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                borderRadius: 8,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                boxSizing: "border-box",
                cursor: "pointer",
                display: "inline-flex",
                height: 30,
                paddingInline: 12,
                ...mText(12, 16, INK, 500),
              }}
            >
              {webT("settings.machines.hub.manageHubAction")}
            </button>
          ) : null}
        </div>
      </div>

      {confirmOpen && recommended !== null ? (
        <HubConfirmPanel
          machine={recommended.machine}
          evaluation={recommended.evaluation}
          busy={busy}
          error={error}
          onConfirm={() => void handleConfirmTakeover()}
          onCancel={() => {
            setConfirmOpen(false);
            setError(null);
          }}
        />
      ) : null}

      {notice !== null ? (
        <div role="status" data-hub-recovery-notice="" style={mText(12, 16, MUTED)}>
          {notice}
        </div>
      ) : null}
    </section>
  );
}

/**
 * Hub role card rendered on Machine Detail when 2+ machines exist or a control plane is active.
 * Gives first-time users a plain 1-line explanation of Hub, clear current role, inline disabled reasons,
 * and a direct switch only when the host advertises an online migration.
 */
export function HubRoleSection({
  machine,
  snapshot,
  live,
  onSetHome,
  onStepDown,
}: {
  readonly machine: FleetMachine;
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onStepDown?: StepDownHandler | undefined;
}) {
  const webT = useWebT();
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const overview = summarizeFleetHub(snapshot, live);
  if (overview.singleMachineQuiet) return null;

  const evaluation = evaluateWebHubCandidate({
    machine,
    snapshot,
    live,
    hostControlsAvailable: onSetHome !== undefined,
  });

  const canStepDown = canStepDownWebHub({
    machine,
    snapshot,
    live,
    stepDownAvailable: onStepDown !== undefined,
  });

  const disabledNote = hubDisabledReasonText(evaluation.disabledReason, webT);
  const showConfirm = confirmOpen && evaluation.canSetAsHub && !evaluation.oneClickSwitch;
  const roleLabel = evaluation.isCurrentHub
    ? webT("settings.machines.hub.roleCurrent")
    : evaluation.isVoter
      ? webT("settings.machines.hub.roleStandby")
      : webT("settings.machines.hub.roleSecondary");

  const ctaLabel =
    evaluation.mode === "takeover"
      ? webT("settings.machines.hub.takeoverShort")
      : webT("settings.machines.hub.setAsHub");

  const handleSetHome = async () => {
    if (onSetHome === undefined || busy || !evaluation.canSetAsHub) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const options: FleetHubMutationOptions =
        evaluation.mode === "takeover"
          ? { confirmTakeover: true }
          : evaluation.mode === "switch"
            ? { confirmSwitch: true }
            : {};
      const res = await onSetHome(machine, options);
      setConfirmOpen(false);
      // Coordinated transfers publish the new role through the fleet snapshot.
      if (!overview.coordinated) setNotice(formatOutcomeNotice(res, machine.status.machine.name, webT));
      setBusy(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  const handleStepDown = async () => {
    if (onStepDown === undefined || busy) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await onStepDown();
      const nextName =
        res && res.homeNodeId
          ? (snapshot?.machines.find((m) => m.status.machine.nodeId === res.homeNodeId)?.status.machine.name ??
            res.homeNodeId)
          : webT("settings.machines.hub.anotherMachine");
      setNotice(formatOutcomeNotice(res, nextName, webT));
      setBusy(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <section
      aria-label={webT("settings.machines.hub.sectionTitle")}
      data-machine-hub-role={machine.status.machine.nodeId}
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        display: "flex",
        flexDirection: "column",
        gap: 10,
        padding: 14,
      }}
    >
      <div style={{ alignItems: "center", display: "flex", gap: 12, justifyContent: "space-between", flexWrap: "wrap" }}>
        <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <span style={mText(13, 18, INK, 600)}>{webT("settings.machines.hub.sectionTitle")}</span>
            <span style={mText(12, 16, MUTED, 500)}>{roleLabel}</span>
          </div>
          <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>
            {webT("settings.machines.hub.conceptExplanation")}
          </p>
        </div>

        {evaluation.isCurrentHub && !overview.coordinated ? (
          <button
            type="button"
            data-machine-step-down=""
            disabled={!canStepDown || busy}
            onClick={() => void handleStepDown()}
            style={{
              all: "unset",
              alignItems: "center",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              borderRadius: 8,
              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              boxSizing: "border-box",
              cursor: canStepDown && !busy ? "pointer" : "default",
              display: "inline-flex",
              flexShrink: 0,
              height: 30,
              opacity: canStepDown && !busy ? 1 : 0.45,
              paddingInline: 12,
              ...mText(12, 16, MUTED, 500),
            }}
          >
            {webT("settings.machines.home.stepDown")}
          </button>
        ) : null}
        {!evaluation.isCurrentHub && !showConfirm ? (
          <button
            type="button"
            data-machine-set-hub={machine.status.machine.nodeId}
            disabled={!evaluation.canSetAsHub || busy}
            onClick={() => {
              if (evaluation.oneClickSwitch) {
                void handleSetHome();
                return;
              }
              setError(null);
              setNotice(null);
              setConfirmOpen(true);
            }}
            style={{
              all: "unset",
              alignItems: "center",
              backgroundColor: evaluation.canSetAsHub ? INK : "var(--goat2-surface, #FFFFFF)",
              borderRadius: 8,
              boxShadow: evaluation.canSetAsHub
                ? undefined
                : "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              boxSizing: "border-box",
              cursor: evaluation.canSetAsHub && !busy ? "pointer" : "default",
              display: "inline-flex",
              flexShrink: 0,
              height: 30,
              opacity: evaluation.canSetAsHub && !busy ? 1 : 0.45,
              paddingInline: 12,
              ...mText(
                12,
                16,
                evaluation.canSetAsHub ? "var(--goat2-primary-ink, #FFFFFF)" : MUTED,
                500,
              ),
            }}
          >
            {busy ? webT("settings.machines.hub.applying") : ctaLabel}
          </button>
        ) : null}
      </div>

      {evaluation.isCurrentHub && !overview.coordinated && !canStepDown && overview.voterNodeIds.length < 3 ? (
        <div data-hub-stepdown-note="" style={mText(12, 16, FAINT)}>
          {webT("settings.machines.hub.stepDownNeedsVoters")}
        </div>
      ) : null}

      {!evaluation.isCurrentHub && disabledNote !== null ? (
        <div data-hub-disabled-reason={evaluation.disabledReason ?? ""} style={mText(12, 16, FAINT)}>
          {disabledNote}
        </div>
      ) : null}

      {evaluation.canSetAsHub && evaluation.sleepProne && !showConfirm ? (
        <div data-hub-sleep-hint="" style={mText(12, 16, MUTED)}>
          {webT("settings.machines.hub.sleepProneWarning")}
        </div>
      ) : null}

      {showConfirm ? (
        <HubConfirmPanel
          machine={machine}
          evaluation={evaluation}
          busy={busy}
          error={error}
          onConfirm={() => void handleSetHome()}
          onCancel={() => {
            setConfirmOpen(false);
            setError(null);
          }}
        />
      ) : null}

      {error !== null && !showConfirm ? (
        <div role="alert" data-hub-role-error="" style={mText(12, 16, SECURITY_RED)}>
          {localizeHostError(error)}
        </div>
      ) : null}

      {notice !== null ? (
        <div role="status" data-hub-role-notice="" style={mText(12, 16, MUTED)}>
          {notice}
        </div>
      ) : null}
    </section>
  );
}
