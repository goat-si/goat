// This computer taking another one's place, as the host reports it (deviceReplacementStore.ts): the steps while it runs,
// then the result. Removing the old computer is offered only when the host says it may go, and only for that computer.
import { useId, useState } from "react";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { CheckIcon } from "../solarEntry.ts";
import {
  armDeviceReplacement,
  cancelDeviceReplacement,
  checkReplacedComputer,
  dismissDeviceReplacement,
  isReplaceRunning,
  replaceResultKey,
  useDeviceReplacement,
} from "./deviceReplacementStore.ts";
import type { ReplacePhase } from "./cloudAccountRecoveryApi.ts";
import { DIALOG_NOTE, DIALOG_TEXT } from "./RecoveryDialog.tsx";

const STEPS: ReadonlyArray<readonly [ReplacePhase, WebTranslationKey]> = [
  ["armed", "authGate.recovery.repJoin"],
  ["enrolling_hub", "authGate.recovery.repEnroll"],
  ["replicating_copy", "authGate.recovery.repCopy"],
  ["switching_hub", "authGate.recovery.repSwitch"],
];

export interface ReplaceProgressCardProps {
  readonly fleet: FleetSnapshot | null;
  /** Opens the removal of that computer; without it the card does not offer one. */
  readonly onRetire?: (nodeId: string) => void;
  /** Leaves out the first step's wait, for a screen that already shows it. */
  readonly hideArmed?: boolean;
}

export function ReplaceProgressCard({ fleet, onRetire, hideArmed = false }: ReplaceProgressCardProps) {
  const tr = useWebT();
  const selectId = useId();
  const { status, busy, checking, dismissedKey, actionError } = useDeviceReplacement();
  const [picked, setPicked] = useState("");
  const phase = status?.phase ?? null;
  if (status === null || phase === null) return null;
  const running = isReplaceRunning(status);
  if (running && hideArmed && phase === "armed") return null;
  if (!running && dismissedKey === replaceResultKey(status)) return null;
  // Withdrawn before anything moved: there is nothing to say.
  if (phase === "cancelled" && status.error === null) return null;

  const old = status.replacingNodeId;
  const localId = findLocalFleetMachine(fleet)?.status.machine.nodeId;
  const others = (fleet?.machines ?? []).filter((m) => m.status.machine.nodeId !== localId);
  const oldMachine = others.find((m) => m.status.machine.nodeId === old);
  const oldName = oldMachine?.status.machine.name || tr("authGate.recovery.repOld");
  const stepIndex = STEPS.findIndex(([step]) => step === phase);
  // The Hub can move on after the replacement; then this computer is not "ready to use" as the one that took over.
  const hubLeft = status.currentHubNodeId !== null && status.currentHubNodeId !== status.targetNodeId;
  const hubNow = (fleet?.machines ?? []).find((m) => m.status.machine.nodeId === status.currentHubNodeId)?.status.machine.name || tr("authGate.recovery.repOther");
  const movedOn = phase === "completed" && hubLeft && status.error === null;
  const title: WebTranslationKey =
    movedOn
      ? "authGate.recovery.repMovedOn"
      : phase === "completed"
      ? "authGate.recovery.repDone"
      : phase === "failed" && !checking
        ? "authGate.recovery.repFailed"
        : phase === "cancelled"
          ? "authGate.recovery.repCancelled"
          : "authGate.recovery.repTitle";
  // A computer that already left the fleet has nothing left to disconnect.
  const canRetire = phase === "completed" && status.canRetirePrevious && old !== null && oldMachine !== undefined && onRetire !== undefined;
  // Asked for before joining, the request could not name the old computer; naming it now lets the host check it.
  // The host checks the chat channels too only while the Hub is here.
  const mustName = phase === "completed" && !hubLeft && old === null && status.error === null && others.length > 0 && onRetire !== undefined;
  // A warning asks the person to put something right on that computer; the host looks again only when asked again.
  const canCheckAgain = ((phase === "completed" && status.error !== null) || (phase === "failed" && checking)) && !hubLeft && old !== null && oldMachine !== undefined;
  const chosen = picked || (others.length === 1 ? (others[0]?.status.machine.nodeId ?? "") : "");

  return (
    <section
      data-replace-progress={phase}
      aria-label={tr("authGate.recovery.repTitle")}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 12,
        wordBreak: "keep-all",
        padding: "16px 18px",
        borderRadius: "var(--radius-row)",
        border: "1px solid var(--border-subtle, var(--goat2-border))",
        backgroundColor: "var(--surface-well, var(--goat2-surface))",
      }}
    >
      <div role="status" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span style={{ ...DIALOG_TEXT, fontWeight: 600 }}>{tr(title, { machine: hubNow })}</span>
        {running ? <span style={DIALOG_NOTE}>{tr(checking ? "authGate.recovery.repChecking" : phase === "armed" ? "authGate.recovery.repArmed" : "authGate.recovery.repActive")}</span> : null}
        {canRetire ? <span style={DIALOG_NOTE}>{tr("authGate.recovery.repRetireHint", { machine: oldName })}</span> : null}
        {phase === "completed" && !canRetire && status.error === null ? <span style={DIALOG_NOTE}>{tr(movedOn ? "authGate.recovery.repMovedOnHint" : "authGate.recovery.repDoneHint")}</span> : null}
        {status.error !== null ? (
          <span data-replace-note="" style={DIALOG_NOTE}><HostErrorText message={status.error} /></span>
        ) : null}
        {canRetire ? <span style={DIALOG_NOTE}>{tr("authGate.recovery.repRoutines")}</span> : null}
      </div>

      {running && !checking ? (
        <ol style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 8 }}>
          {STEPS.map(([step, key], index) => {
            const done = index < stepIndex;
            const current = index === stepIndex;
            return (
              <li
                key={step}
                data-replace-step={step}
                data-state={done ? "done" : current ? "current" : "next"}
                aria-current={current ? "step" : undefined}
                style={{ ...DIALOG_NOTE, display: "flex", alignItems: "center", gap: 8, ...(current ? { color: DIALOG_TEXT.color, fontWeight: 600 } : {}) }}
              >
                <span
                  aria-hidden="true"
                  style={{
                    width: 18,
                    height: 18,
                    flexShrink: 0,
                    boxSizing: "border-box",
                    display: "inline-flex",
                    alignItems: "center",
                    justifyContent: "center",
                    borderRadius: "50%",
                    fontSize: 12,
                    fontVariantNumeric: "tabular-nums",
                    border: "1px solid " + (current ? "currentColor" : "var(--goat2-border-strong)"),
                  }}
                >
                  {done ? <CheckIcon size={12} /> : index + 1}
                </span>
                {tr(key)}
              </li>
            );
          })}
        </ol>
      ) : null}

      {mustName ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <label htmlFor={selectId} style={DIALOG_NOTE}>{tr("authGate.recovery.repWhich")}</label>
          <select id={selectId} className="goat2-modal-select" data-replace-which="" value={chosen} disabled={busy !== null} onChange={(event) => setPicked(event.target.value)}>
            {others.length > 1 ? <option value="" /> : null}
            {others.map((m) => (
              <option key={m.status.machine.nodeId} value={m.status.machine.nodeId}>{m.status.machine.name}</option>
            ))}
          </select>
        </div>
      ) : null}

      {actionError !== null ? (
        <p role="alert" style={{ ...DIALOG_NOTE, color: "var(--goat2-danger-text)" }}><HostErrorText message={actionError} /></p>
      ) : null}

      <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        {running && !checking ? (
          <button type="button" className="goat2-modal-btn" data-replace-cancel="" disabled={busy !== null} onClick={() => void cancelDeviceReplacement()}>
            {tr("authGate.recovery.repCancel")}
          </button>
        ) : null}
        {mustName ? (
          <button
            type="button"
            className="goat2-modal-btn"
            data-replace-name-old=""
            disabled={busy !== null || chosen === ""}
            onClick={() => void checkReplacedComputer(chosen)}
          >
            {tr("authGate.recovery.repWhichAction")}
          </button>
        ) : null}
        {canCheckAgain && old !== null ? (
          <button type="button" className="goat2-modal-btn" data-replace-check="" disabled={busy !== null} onClick={() => void checkReplacedComputer(old)}>
            {tr("authGate.recovery.repWhichAction")}
          </button>
        ) : null}
        {phase === "failed" && !checking ? (
          <button
            type="button"
            className="goat2-modal-btn"
            data-replace-retry=""
            disabled={busy !== null}
            onClick={() =>
              void armDeviceReplacement({ preferMakeHub: true, ...(old !== null ? { replacingNodeId: old, expectedPreviousHubNodeId: old } : {}) })
            }
          >
            {tr("authGate.recovery.repRetry")}
          </button>
        ) : null}
        {canRetire && old !== null ? (
          <button type="button" className="goat2-modal-btn" data-variant="danger" data-replace-retire={old} disabled={busy !== null} onClick={() => onRetire?.(old)}>
            {tr("authGate.recovery.repRetire", { machine: oldName })}
          </button>
        ) : null}
        {running ? null : (
          <button type="button" className="goat2-modal-btn" data-replace-dismiss="" onClick={dismissDeviceReplacement}>
            {tr(canRetire ? "authGate.recovery.repKeep" : "authGate.recovery.repDismiss")}
          </button>
        )}
      </div>
    </section>
  );
}
