// Settings > Bots: the question before a bot is deleted for good. A dialog over the page, so its answer is in sight
// wherever the card stands, and the keyboard stays in it. The red button waits for the bot's exact name.
import { useId, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { modalDialogRef } from "../../ui-state/modalDialogRef.ts";
import { fieldStyle, InlineError } from "./ui.tsx";

/** A catalog sentence with a node (the bot's name in bold) where its {name} placeholder is. */
function withNode(template: string, node: ReactNode): ReactNode {
  const at = template.indexOf("{name}");
  return at < 0 ? template : <>{template.slice(0, at)}{node}{template.slice(at + "{name}".length)}</>;
}

export function DeleteBotDialog({ botName, archived, busy, disabled, error, onTyping, onCancel, onDelete }: {
  readonly botName: string;
  readonly archived: boolean;
  readonly busy: boolean;
  readonly disabled: boolean;
  readonly error: string | null;
  readonly onTyping: () => void;
  readonly onCancel: () => void;
  readonly onDelete: () => void;
}): ReactNode {
  const tr = useWebT();
  const locale = useWebLocale();
  const titleId = useId();
  const inputId = useId();
  const [typed, setTyped] = useState("");
  const cancel = () => { if (!busy) onCancel(); };
  const modal = (
    <div data-delete-bot-backdrop="" onClick={(event) => { if (event.target === event.currentTarget) cancel(); }}
      style={{ alignItems: "center", backgroundColor: "var(--goat2-backdrop-scrim)", display: "flex", inset: 0, justifyContent: "center", padding: 16, position: "fixed", zIndex: 80 }}>
      <div ref={modalDialogRef} role="alertdialog" aria-modal="true" aria-labelledby={titleId} data-delete-bot-dialog="" tabIndex={-1}
        style={{ backgroundColor: "var(--surface-popover)", border: "1px solid var(--border-bevel-inner)", borderRadius: "var(--radius-card)", boxShadow: "var(--goat2-shadow-dialog)", boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 14, maxHeight: "calc(100dvh - 32px)", maxWidth: 440, outline: "none", overflowY: "auto", padding: 20, width: "100%", wordBreak: locale === "ko" ? "keep-all" : undefined }}>
        <div id={titleId} style={text(13, INK)}>{tr(archived ? "settings.bot.lifecycle.deleteConfirm" : "settings.bot.lifecycle.deleteConfirmActive", { name: botName })}</div>
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <label htmlFor={inputId} style={text(12, MUTED, 500)}>{withNode(tr("settings.bot.lifecycle.typeToConfirm"), <strong style={{ color: INK, fontWeight: 600 }}>{botName}</strong>)}</label>
          <input id={inputId} aria-label={tr("settings.bot.lifecycle.typeToConfirm", { name: botName })} value={typed} autoComplete="off" spellCheck={false}
            onChange={(event) => { setTyped(event.target.value); onTyping(); }} style={fieldStyle(false)} />
        </div>
        {error ? <InlineError>{error}</InlineError> : null}
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
          <Button actionId="cancel" onClick={cancel} disabled={busy}>{tr("settings.bot.cancel")}</Button>
          <Button danger onClick={() => { if (typed === botName) onDelete(); }} disabled={disabled || typed !== botName}>{tr("settings.bot.lifecycle.deleteName", { name: botName })}</Button>
        </div>
      </div>
    </div>
  );
  return typeof document === "undefined" ? modal : createPortal(modal, document.body);
}
