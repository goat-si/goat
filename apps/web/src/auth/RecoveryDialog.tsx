// The dialog frame of the account recovery screens: labelled, focus kept inside, Escape closes it unless it is busy or
// the key belongs to an IME composition.
import { useId, type KeyboardEvent, type ReactNode } from "react";
import "./recessedOnboarding.css";
import { useWebT } from "../i18n/index.ts";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";
import { XIcon } from "../solarEntry.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const CLOSE = "data-recovery-close";

/** The trap hears keys only from inside. A focused control that goes away drops the focus to the page, so those too. */
function keepFocusInside(node: HTMLDivElement | null) {
  if (!node) return undefined;
  const release = attachModalFocusTrap(node);
  const onPageKey = (event: globalThis.KeyboardEvent) => {
    if (document.activeElement !== null && document.activeElement !== document.body) return;
    if (event.key === "Tab") {
      event.preventDefault();
      node.focus();
    } else if (event.key === "Escape") {
      node.querySelector<HTMLButtonElement>("[" + CLOSE + "]")?.click();
    }
  };
  document.addEventListener("keydown", onPageKey);
  return () => {
    document.removeEventListener("keydown", onPageKey);
    release();
  };
}

export interface RecoveryDialogProps {
  readonly name: string;
  readonly title: string;
  readonly busy?: boolean;
  readonly onClose: () => void;
  readonly children: ReactNode;
  readonly footer: ReactNode;
}

export function RecoveryDialog({ name, title, busy = false, onClose, children, footer }: RecoveryDialogProps) {
  const tr = useWebT();
  const titleId = useId();
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Escape" || busy || isImeComposingEvent(event)) return;
    event.preventDefault();
    event.stopPropagation();
    onClose();
  };
  return (
    <div className="goat2-modal-backdrop" style={{ zIndex: 1000 }} onKeyDown={onKeyDown}>
      <div
        ref={keepFocusInside}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        data-recovery-dialog={name}
        className="goat2-modal-dialog"
        style={{ maxWidth: 480, wordBreak: "keep-all", overflowWrap: "break-word" }}
      >
        <div className="goat2-modal-header">
          <h2 id={titleId} className="goat2-modal-title">{title}</h2>
          <button
            type="button"
            className="goat2-modal-close"
            {...{ [CLOSE]: "" }}
            aria-label={tr("authGate.recovery.repDismiss")}
            disabled={busy}
            onClick={onClose}
          >
            <XIcon size={16} />
          </button>
        </div>
        <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 14 }}>{children}</div>
        <div className="goat2-modal-footer">{footer}</div>
      </div>
    </div>
  );
}

/** Text styles shared by the recovery dialogs and cards; colours come from the theme only. */
export const DIALOG_TEXT = { margin: 0, fontSize: 13, lineHeight: "20px", color: "var(--fg-primary, var(--goat2-ink))" } as const;
export const DIALOG_NOTE = { margin: 0, fontSize: 12, lineHeight: "18px", color: "var(--fg-muted, var(--goat2-muted))" } as const;
export const DIALOG_ALERT = {
  margin: 0,
  padding: "10px 12px",
  borderRadius: "calc(var(--radius-control) - 2px)",
  border: "1px solid var(--goat2-danger-border)",
  fontSize: 12,
  lineHeight: "18px",
  color: "var(--goat2-danger-text)",
} as const;
