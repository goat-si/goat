// Explicit confirmation dialog for Bot Memory Reset (`reset_bot_memory`).
// Neutral L3 overlay (--surface-popover) with destructive accent reserved strictly for the final
// confirmed wipe button (FE-COLOR-RESTRAINT-01).
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { BotMemoryResetResult, MachineRef } from "@goat2/contracts-rs";
import { newId } from "../../host/client.ts";
import { useClient } from "../../host/HostProvider.tsx";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { attachModalFocusTrap } from "../../ui-state/modalFocusTrap.ts";
import { BORDER, InlineError, SUBTLE } from "./ui.tsx";

export interface ResetBotMemoryDialogProps {
  readonly botId: string;
  readonly botName: string;
  readonly machine?: MachineRef | null | undefined;
  readonly onClose: () => void;
  readonly onReset?: ((result: BotMemoryResetResult) => void) | undefined;
}

export function ResetBotMemoryDialog({
  botId,
  botName,
  machine = null,
  onClose,
  onReset,
}: ResetBotMemoryDialogProps): ReactNode {
  const tr = useWebT();
  const client = useClient();
  // A changed selection or Hub must never retarget an open confirmation.
  const [selection] = useState(() => ({
    client, botId, nodeId: machine?.nodeId, clientRequestId: newId(),
    owner: machine ? client.remoteBotOwner(machine.nodeId, botId) : null,
  }));
  const titleId = useId();
  const descId = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Bind Escape key to close the Bot Memory Reset confirmation modal while open.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const dialog = useRef<HTMLDivElement | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- The keyboard belongs to the open dialog, on Cancel first.
  useEffect(() => (dialog.current ? attachModalFocusTrap(dialog.current) : undefined), []);

  const confirmReset = () => {
    if (busy) return;
    if (selection.client !== client || selection.botId !== botId || selection.nodeId !== machine?.nodeId
      || (machine && !selection.owner)) {
      setError(tr("settings.bot.memory.resetFailed"));
      return;
    }
    setBusy(true);
    setError(null);
    void client
      .command({
        type: "reset_bot_memory",
        botId,
        ...(machine && selection.owner ? { machine, expectedPoolOwner: selection.owner } : {}),
      }, selection.clientRequestId)
      .then(
        (res) => {
          setBusy(false);
          if (!res.ok) {
            setError(res.error?.message ?? tr("settings.bot.memory.resetFailed"));
            return;
          }
          if (res.value?.botMemoryReset) {
            onReset?.(res.value.botMemoryReset);
          }
          onClose();
        },
        (err: unknown) => {
          setBusy(false);
          setError(err instanceof Error ? err.message : tr("settings.bot.memory.resetFailed"));
        },
      );
  };

  const modal = (
    <div
      data-reset-bot-memory-backdrop=""
      onClick={() => {
        if (!busy) onClose();
      }}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-scrim, rgba(0, 0, 0, 0.48))",
        display: "flex",
        inset: 0,
        justifyContent: "center",
        padding: 16,
        position: "fixed",
        zIndex: 80,
      }}
    >
      <div
        ref={dialog}
        tabIndex={-1}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descId}
        data-reset-bot-memory-dialog={botId}
        onClick={(e) => e.stopPropagation()}
        style={{
          backgroundColor: "var(--surface-popover)",
          border: "1px solid var(--border-bevel-inner, " + BORDER + ")",
          borderRadius: "var(--radius-menu)",
          boxShadow: "var(--composer-float)",
          display: "flex",
          flexDirection: "column",
          gap: 14,
          maxWidth: 440,
          padding: 20,
          width: "100%",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <h2 id={titleId} style={{ margin: 0, ...text(15, INK, 600) }}>
            {tr("settings.bot.memory.resetDialogTitle", { name: botName })}
          </h2>
          <p id={descId} style={{ margin: 0, ...text(13, MUTED) }}>
            {tr("settings.bot.memory.resetDialogLead", { name: botName })}
          </p>
        </div>

        <div
          style={{
            backgroundColor: "var(--surface-code-well, " + SUBTLE + ")",
            border: "1px solid " + BORDER,
            borderRadius: "var(--radius-control)",
            display: "flex",
            flexDirection: "column",
            gap: 10,
            padding: "12px 14px",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, INK, 600)}>{tr("settings.bot.memory.resetWipedHeading")}</span>
            <span style={text(12, MUTED)}>
              {tr("settings.bot.memory.resetWipedBody", { name: botName, botId })}
            </span>
          </div>
          <div style={{ borderTop: "1px solid " + BORDER, paddingTop: 10, display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, INK, 600)}>{tr("settings.bot.memory.resetKeptHeading")}</span>
            <span style={text(12, MUTED)}>
              {tr("settings.bot.memory.resetKeptBody")}
            </span>
          </div>
        </div>

        {error ? <InlineError>{error}</InlineError> : null}

        <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button onClick={onClose} disabled={busy}>
            {tr("settings.bot.cancel")}
          </Button>
          <Button
            danger
            disabled={busy}
            onClick={() => void confirmReset()}
            label={tr("settings.bot.memory.resetConfirmAction")}
          >
            {busy
              ? tr("settings.bot.memory.resetting")
              : tr("settings.bot.memory.resetConfirmAction")}
          </Button>
        </div>
      </div>
    </div>
  );

  if (typeof document === "undefined") return modal;
  return createPortal(modal, document.body);
}
