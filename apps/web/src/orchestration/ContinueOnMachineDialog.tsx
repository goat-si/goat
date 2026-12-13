// "Continue on another machine" worktree pack handoff dialog (P15-PR6).
// Transfers unpushed commits + uncommitted edits over Pen 2 (`PackOffer::chunk` -> `HandoffStaging` -> `restore_pack`).
import { useId, useState, type ReactNode } from "react";
import { XIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import { ErrorLine } from "../providers/ui.tsx";

export interface HandoffPeerMachine {
  readonly nodeId: string;
  readonly name: string;
  readonly online: boolean;
}

export interface ContinueOnMachineDialogProps {
  readonly machines: readonly HandoffPeerMachine[];
  readonly onTransfer: (targetNodeId: string) => Promise<void>;
  readonly onClose: () => void;
}

export function ContinueOnMachineDialog({
  machines,
  onTransfer,
  onClose,
}: ContinueOnMachineDialogProps): ReactNode {
  const t = useWebT();
  const titleId = useId();
  const selectId = useId();
  const onlineMachines = machines.filter((m) => m.online);
  const [selectedNodeId, setSelectedNodeId] = useState<string>(onlineMachines[0]?.nodeId ?? "");
  const [transferring, setTransferring] = useState(false);
  const [doneMachine, setDoneMachine] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleStart = async () => {
    const target = onlineMachines.find((m) => m.nodeId === selectedNodeId) ?? onlineMachines[0];
    if (!target) return;
    setTransferring(true);
    setError(null);
    setDoneMachine(null);
    try {
      await onTransfer(target.nodeId);
      setDoneMachine(target.name);
    } catch (err: unknown) {
      setError(err instanceof Error && err.message ? err.message : t("worktree.continueOnMachine.failed"));
    }
    setTransferring(false);
  };

  return (
    <section
      role="dialog"
      aria-labelledby={titleId}
      data-continue-on-machine-dialog=""
      className="goat2-modal-dialog"
      style={{ maxWidth: 480, boxShadow: "none", animation: "none" }}
    >
      <div className="goat2-modal-header">
        <div style={{ minWidth: 0, flex: 1 }}>
          <h2 id={titleId} className="goat2-modal-title">{t("worktree.continueOnMachine.title")}</h2>
          <p className="goat2-modal-description">{t("worktree.continueOnMachine.description")}</p>
        </div>
        <button
          type="button"
          className="goat2-modal-close"
          disabled={transferring}
          onClick={onClose}
          aria-label={t("worktree.continueOnMachine.cancel")}
        >
          <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
        </button>
      </div>

      <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {onlineMachines.length === 0 ? (
          <div data-continue-no-machines="" style={{ fontSize: 12.5, color: "var(--fg-muted, var(--goat2-muted))" }}>
            {t("worktree.continueOnMachine.noMachines")}
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <label htmlFor={selectId} style={{ fontSize: 12.5, fontWeight: 500, color: "var(--fg-primary, var(--goat2-ink))" }}>
              {t("worktree.continueOnMachine.machineLabel")}
            </label>
            <select
              id={selectId}
              data-continue-machine-select=""
              className="goat2-modal-select"
              disabled={transferring}
              value={selectedNodeId}
              onChange={(e) => setSelectedNodeId(e.target.value)}
            >
              {onlineMachines.map((m) => (
                <option key={m.nodeId} value={m.nodeId}>
                  {m.name}
                </option>
              ))}
            </select>
          </div>
        )}

        <ErrorLine error={error} />
        {doneMachine ? (
          <div role="status" data-continue-done="" style={{ fontSize: 12.5, fontWeight: 500, color: "var(--fg-primary, var(--goat2-ink))" }}>
            {t("worktree.continueOnMachine.done", { machine: doneMachine })}
          </div>
        ) : null}
      </div>

      <div className="goat2-modal-footer">
        <button type="button" className="goat2-modal-btn" disabled={transferring} onClick={onClose}>
          {t("worktree.continueOnMachine.cancel")}
        </button>
        <button
          type="button"
          className="goat2-modal-btn"
          data-variant="primary"
          data-continue-start-btn=""
          disabled={transferring || onlineMachines.length === 0}
          onClick={() => void handleStart()}
        >
          {transferring
            ? t("worktree.continueOnMachine.transferring")
            : t("worktree.continueOnMachine.startCta")}
        </button>
      </div>
    </section>
  );
}
