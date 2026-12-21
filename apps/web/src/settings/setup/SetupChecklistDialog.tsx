// Shared shell for the setup checklists (Settings > Computer use, Settings > Devices): a compact modal
// with a progress pill and one stacked row per requirement. Each row shows a live indicator, a title,
// one plain line, and at most one action; ready rows lose their action and say so. Monochrome chrome:
// color only on the ready check and the waiting/blocked marks.
import { useEffect, useId, useRef, type ReactNode } from "react";
import type { SetupRowStatus } from "@goat2/client";
import { Button, FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { useLatestRef } from "../../lib/useLatest.ts";
import { observeVisibleAnimation } from "../../lib/visibleAnimation.ts";
import { AlertTriangleIcon, CheckIcon } from "../memory/memoryIcons.tsx";
import { attachModalFocusTrap } from "../memory/memoryPageHelpers.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import "./setupChecklist.css";

export interface SetupChecklistRowView {
  readonly id: string;
  readonly status: SetupRowStatus;
  readonly title: string;
  readonly detail: string;
  readonly note?: string | undefined;
  /** Shown on the right of a row that is not ready yet (pending, waiting, blocked, optional). */
  readonly statusLabel: string;
  /** The row's one action; null shows the status label instead. */
  readonly actionLabel: string | null;
  readonly actionBusy?: boolean | undefined;
}

export interface SetupChecklistDialogProps {
  readonly open: boolean;
  readonly kind: "computer-use" | "phone-use";
  readonly title: string;
  readonly subtitle: string;
  readonly progressLabel: string;
  readonly complete: boolean;
  readonly rows: readonly SetupChecklistRowView[];
  readonly readyLabel: string;
  readonly allSetLabel: string;
  readonly doneLabel: string;
  readonly laterLabel: string;
  readonly closeLabel: string;
  /** One line above the footer (an action failed). */
  readonly error?: string | null | undefined;
  readonly onAction: (rowId: string) => void;
  readonly onClose: () => void;
  /** Recovery disclosure under the rows. */
  readonly children?: ReactNode;
}

function Indicator({ status, index }: { readonly status: SetupRowStatus; readonly index: number }) {
  if (status === "ready") {
    return (
      <span data-setup-indicator="ready" className="goat2-setup-indicator goat2-setup-indicator-ready">
        <CheckIcon size={13} />
      </span>
    );
  }
  if (status === "waiting") {
    return (
      <span
        ref={observeVisibleAnimation}
        data-setup-indicator="waiting"
        className="goat2-setup-indicator goat2-setup-spinner"
        aria-hidden="true"
      />
    );
  }
  if (status === "blocked") {
    return (
      <span data-setup-indicator="blocked" className="goat2-setup-indicator goat2-setup-indicator-blocked">
        <AlertTriangleIcon size={13} />
      </span>
    );
  }
  return (
    <span data-setup-indicator={status} className="goat2-setup-indicator goat2-setup-indicator-step" aria-hidden="true">
      {index + 1}
    </span>
  );
}

export function SetupChecklistDialog(props: SetupChecklistDialogProps) {
  const { open, onClose } = props;
  const titleId = useId();
  const subtitleId = useId();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  // The latest onClose without re-running the trap: a parent re-render (a permissions poll) must
  // not move keyboard focus back to the first control.
  const onCloseRef = useLatestRef(onClose);

  // oxlint-disable-next-line goat/react-effect-budget -- Modal focus entry, Tab trap, Escape close and focus restore while the setup checklist is open.
  useEffect(() => {
    if (!open) return;
    const detachFocus = dialogRef.current ? attachModalFocusTrap(dialogRef.current) : undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !isImeComposingEvent(event)) {
        event.preventDefault();
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      detachFocus?.();
    };
  }, [open, onCloseRef]);

  if (!open) return null;

  return (
    <div
      className="goat2-setup-backdrop"
      data-setup-backdrop={props.kind}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={subtitleId}
        data-setup-dialog={props.kind}
        className="goat2-setup-dialog"
      >
        <header style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <h2 id={titleId} style={{ ...text(15, INK, 600), margin: 0 }}>
              {props.title}
            </h2>
            <p id={subtitleId} style={{ ...text(12, MUTED), margin: 0 }}>
              {props.subtitle}
            </p>
          </div>
          <span data-setup-progress="" className="goat2-setup-progress" aria-live="polite">
            {props.progressLabel}
          </span>
        </header>

        <ol className="goat2-setup-rows" data-setup-rows="">
          {props.rows.map((row, index) => (
            <li key={row.id} data-setup-row={row.id} data-setup-status={row.status} className="goat2-setup-row">
              <Indicator status={row.status} index={index} />
              <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, flex: "1 1 auto" }}>
                <span style={text(13, INK, 500)}>{row.title}</span>
                <span style={text(12, MUTED)}>{row.detail}</span>
                {row.note ? <span style={text(12, FAINT)}>{row.note}</span> : null}
              </div>
              <div style={{ flexShrink: 0, display: "flex", alignItems: "center" }}>
                {row.status === "ready" ? (
                  <span data-setup-row-ready="" style={text(12, MUTED, 500)}>
                    {props.readyLabel}
                  </span>
                ) : row.actionLabel ? (
                  <Button
                    primary={row.status === "pending"}
                    disabled={row.actionBusy === true}
                    onClick={() => props.onAction(row.id)}
                    label={`${row.actionLabel}: ${row.title}`}
                  >
                    {row.actionLabel}
                  </Button>
                ) : (
                  <span data-setup-row-status="" style={text(12, FAINT, 500)}>
                    {row.statusLabel}
                  </span>
                )}
              </div>
            </li>
          ))}
        </ol>

        {props.children}

        {props.error ? (
          <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
            {props.error}
          </p>
        ) : null}

        <footer style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
          <span data-setup-all-set={props.complete ? "" : undefined} style={text(12, props.complete ? INK : FAINT, 500)}>
            {props.complete ? props.allSetLabel : ""}
          </span>
          <div style={{ display: "flex", gap: 8 }}>
            {props.complete ? (
              <Button primary onClick={onClose}>
                {props.doneLabel}
              </Button>
            ) : (
              <Button onClick={onClose}>{props.laterLabel}</Button>
            )}
          </div>
        </footer>
      </div>
    </div>
  );
}

