// "Continue on another machine" worktree pack handoff dialog (P15-PR6).
// Transfers unpushed commits + uncommitted edits over Pen 2 (`PackOffer::chunk` -> `HandoffStaging` -> `restore_pack`).
import { useState, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { ErrorLine, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { CARD_STYLE, PRIMARY_BUTTON, SECONDARY_BUTTON } from "../settings/projects/styles.tsx";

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
      aria-label={t("worktree.continueOnMachine.title")}
      data-continue-on-machine-dialog=""
      style={{ ...CARD_STYLE, maxWidth: 480, width: "100%" }}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("worktree.continueOnMachine.title")}</h2>
        <p style={{ ...text(12, MUTED), margin: 0 }}>{t("worktree.continueOnMachine.description")}</p>
      </div>

      {onlineMachines.length === 0 ? (
        <div data-continue-no-machines="" style={text(12, FAINT)}>
          {t("worktree.continueOnMachine.noMachines")}
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <label htmlFor="continue-machine-select" style={text(13, INK, 500)}>
            {t("worktree.continueOnMachine.machineLabel")}
          </label>
          <select
            id="continue-machine-select"
            data-continue-machine-select=""
            disabled={transferring}
            value={selectedNodeId}
            onChange={(e) => setSelectedNodeId(e.target.value)}
            style={{
              padding: "7px 10px",
              borderRadius: 8,
              border: `1px solid ${LINE}`,
              backgroundColor: "var(--surface-well, #FFFFFF)",
              color: INK,
              fontSize: 13,
            }}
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
        <div role="status" data-continue-done="" style={text(12, INK, 500)}>
          {t("worktree.continueOnMachine.done", { machine: doneMachine })}
        </div>
      ) : null}

      <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
        <button type="button" disabled={transferring} onClick={onClose} style={SECONDARY_BUTTON}>
          {t("worktree.continueOnMachine.cancel")}
        </button>
        <button
          type="button"
          data-continue-start-btn=""
          disabled={transferring || onlineMachines.length === 0}
          onClick={() => void handleStart()}
          style={PRIMARY_BUTTON}
        >
          {transferring
            ? t("worktree.continueOnMachine.transferring")
            : t("worktree.continueOnMachine.startCta")}
        </button>
      </div>
    </section>
  );
}
