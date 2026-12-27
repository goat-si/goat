import { useId, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { modalDialogRef } from "../../ui-state/modalDialogRef.ts";
import { InlineError } from "./ui.tsx";

export function ArchiveBotConfirmation({ botName, busy, disabled, error, onCancel, onArchive, portal = true }: {
  readonly botName: string;
  readonly busy: boolean;
  readonly disabled: boolean;
  readonly error: string | null;
  readonly onCancel: () => void;
  readonly onArchive: () => void;
  readonly portal?: boolean;
}): ReactNode {
  const tr = useWebT();
  const locale = useWebLocale();
  const titleId = useId();
  const body = (
    <div ref={modalDialogRef} role="alertdialog" aria-modal="true" aria-labelledby={titleId} data-archive-bot-dialog="" tabIndex={-1}
      style={{ backgroundColor: "var(--surface-popover)", border: "1px solid var(--border-bevel-inner)", borderRadius: "var(--radius-card)", boxShadow: "var(--goat2-shadow-dialog)", boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 14, maxWidth: 440, outline: "none", padding: 20, width: "100%", wordBreak: locale === "ko" ? "keep-all" : undefined }}>
      <div id={titleId} style={text(13, INK)}>{tr("settings.bot.lifecycle.archiveConfirm", { name: botName })}</div>
      {error ? <InlineError>{error}</InlineError> : null}
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
        <Button actionId="cancel" onClick={onCancel} disabled={busy}>{tr("settings.bot.cancel")}</Button>
        <Button primary onClick={onArchive} disabled={disabled}>{tr("settings.bot.lifecycle.archiveName", { name: botName })}</Button>
      </div>
      <div style={text(12, MUTED)}>{tr("settings.bot.archived.body")}</div>
    </div>
  );
  const modal = <div data-archive-bot-dialog-backdrop="" onClick={(event) => { if (event.target === event.currentTarget && !busy) onCancel(); }}
    style={{ alignItems: "center", backgroundColor: "var(--goat2-backdrop-scrim)", display: "flex", inset: 0, justifyContent: "center", padding: 16, position: "fixed", zIndex: 80 }}>{body}</div>;
  if (!portal) {
    return body;
  }
  return typeof document === "undefined" ? modal : createPortal(modal, document.body);
}
