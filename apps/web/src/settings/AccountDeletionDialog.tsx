// Dedicated C4 step-by-step Account Deletion Confirmation Dialog (App Store 5.1.1(v) & Play Policy).
// Zero raw hex literals (semantic tokens only), full keyboard & ARIA support.
import { useEffect, useEffectEvent, useId, useRef, useState, type CSSProperties } from "react";
import { TriangleAlertIcon, XIcon } from "../solarEntry.ts";

function TrashSvg() {
  return (
    <svg width={13} height={13} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M3 6h18" />
      <path d="M8 6V4h8v2" />
      <path d="M19 6l-1 14H6L5 6" />
      <path d="M10 11v6" />
      <path d="M14 11v6" />
    </svg>
  );
}
import {
  DELETE_ACCOUNT_CONFIRM_PHRASE,
  type DeleteAccountStep,
} from "../auth/cloudAccountManage.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { attachModalFocusTrap } from "../ui-state/modalFocusTrap.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  INPUT_STYLE,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  disabledStyle,
} from "./projects/styles.tsx";

const OVERLAY_STYLE: CSSProperties = {
  position: "fixed",
  inset: 0,
  zIndex: 120,
  backgroundColor: "color-mix(in srgb, black 54%, transparent)",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  padding: 20,
};
const DIALOG_STYLE: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 540,
  maxHeight: "90vh",
  overflowY: "auto",
  backgroundColor: "var(--goat2-surface)",
  border: "1px solid var(--goat2-border-strong)",
  borderRadius: "var(--radius-menu)",
  boxShadow: "var(--goat2-shadow-dialog)",
  padding: "20px 22px",
  display: "flex",
  flexDirection: "column",
  gap: 14,
  outline: "none",
};
const HEADER_ROW: CSSProperties = {
  display: "flex",
  alignItems: "flex-start",
  justifyContent: "space-between",
  gap: 12,
};
const CLOSE_BUTTON: CSSProperties = {
  backgroundColor: "transparent",
  border: "1px solid var(--goat2-border)",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: 5,
  color: MUTED,
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
};
const LIST_STYLE: CSSProperties = {
  margin: 0,
  paddingLeft: 18,
  display: "flex",
  flexDirection: "column",
  gap: 4,
  ...text(12, MUTED),
};
const WARN_BOX: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  padding: "10px 12px",
  display: "flex",
  flexDirection: "column",
  gap: 4,
};
const FIELD_STACK: CSSProperties = { display: "flex", flexDirection: "column", gap: 6 };
const CHECKBOX_ROW: CSSProperties = {
  display: "flex",
  alignItems: "flex-start",
  gap: 8,
  cursor: "pointer",
  ...text(12, INK, 500),
};
const PHRASE_CHIP: CSSProperties = {
  display: "inline-block",
  backgroundColor: "var(--goat2-surface-muted)",
  border: "1px solid var(--goat2-border)",
  borderRadius: "max(1px, calc(var(--radius-mark) - 1px))",
  padding: "1px 6px",
  ...text(12, INK, 600),
  ...MONO_TEXT,
};
const FOOTER_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "flex-end",
  gap: 8,
  paddingTop: 12,
  borderTop: `1px solid ${LINE}`,
  flexWrap: "wrap",
};
const DANGER_SUBMIT_BUTTON: CSSProperties = {
  backgroundColor: "var(--danger-fill)",
  border: "1px solid transparent",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "6px 14px",
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  ...text(12, "var(--fg-on-danger)", 600),
};

export interface AccountDeletionDialogProps {
  readonly open: boolean;
  readonly retryMode: boolean;
  readonly email?: string | null | undefined;
  readonly activeRunsCount?: number | null | undefined;
  readonly busy: boolean;
  readonly inFlight: boolean;
  readonly steps: ReadonlyArray<DeleteAccountStep>;
  readonly error?: string | null | undefined;
  readonly onClose: () => void;
  readonly onConfirmDelete: (input: {
    readonly confirmPhrase: string;
    readonly confirmEmail?: string | null;
  }) => Promise<void> | void;
}

export function AccountDeletionDialog({
  open,
  retryMode,
  email,
  activeRunsCount,
  busy,
  inFlight,
  steps,
  error,
  onClose,
  onConfirmDelete,
}: AccountDeletionDialogProps) {
  const webT = useWebT();
  const titleId = useId();
  const emailInputId = useId();
  const phraseInputId = useId();
  const [acknowledged, setAcknowledged] = useState(false);
  const [typedEmail, setTypedEmail] = useState("");
  const [typedPhrase, setTypedPhrase] = useState("");

  const dialog = useRef<HTMLDivElement | null>(null);
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    // The Settings page closes on an Escape nobody took.
    event.preventDefault();
    event.stopPropagation();
    if (!busy) onClose();
  });
  // oxlint-disable-next-line goat/react-effect-budget -- Escape and the keyboard belong to the open dialog.
  useEffect(() => {
    if (!open) return;
    const detach = dialog.current ? attachModalFocusTrap(dialog.current) : undefined;
    const listen = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listen, true);
    return () => { window.removeEventListener("keydown", listen, true); detach?.(); };
  }, [open]);

  if (!open) return null;

  const trimmedExpectedEmail = (email ?? "").trim();
  const requireEmail = !retryMode && trimmedExpectedEmail.length > 0;
  const emailMatches =
    !requireEmail || typedEmail.trim().toLowerCase() === trimmedExpectedEmail.toLowerCase();
  const phraseMatches = typedPhrase === DELETE_ACCOUNT_CONFIRM_PHRASE;
  const canSubmit = !busy && !inFlight && acknowledged && emailMatches && phraseMatches;
  const hasActiveRuns = typeof activeRunsCount === "number" && activeRunsCount > 0;

  const handleSubmit = () => {
    if (!canSubmit) return;
    void onConfirmDelete({
      confirmPhrase: typedPhrase,
      ...(requireEmail ? { confirmEmail: typedEmail.trim() } : {}),
    });
  };

  return (
    <div
      role="presentation"
      data-account-delete-overlay=""
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
      style={OVERLAY_STYLE}
    >
      <div
        ref={dialog}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-account-delete-dialog=""
        style={DIALOG_STYLE}
      >
        <div style={HEADER_ROW}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <TriangleAlertIcon
              size={18}
              style={{ color: "var(--signal-danger, var(--goat2-danger))", flexShrink: 0 }}
            />
            <h2 id={titleId} style={{ ...text(15, INK, 600), margin: 0 }}>
              {webT(
                retryMode
                  ? "settings.account.deleteDialogRetryTitle"
                  : "settings.account.deleteDialogTitle",
              )}
            </h2>
          </div>
          <button
            type="button"
            data-account-delete-close=""
            aria-label={webT("settings.account.cancelAction")}
            disabled={busy}
            onClick={onClose}
            style={{ ...CLOSE_BUTTON, ...disabledStyle(busy) }}
          >
            <XIcon size={14} />
          </button>
        </div>

        <p style={{ ...text(13, MUTED), margin: 0 }}>
          {webT(
            retryMode
              ? "settings.account.deleteDialogRetryLead"
              : "settings.account.deleteDialogLead",
          )}
        </p>

        {/* Honest Before You Delete breakdown (App Store 5.1.1(v) & Play Policy) */}
        <div data-account-delete-impact="" style={SUBTLE_BOX_STYLE}>
          <div style={text(12, INK, 600)}>{webT("settings.account.deleteRemovedHeading")}</div>
          <ul style={LIST_STYLE}>
            <li>{webT("settings.account.deleteRemovedCloudIdentity")}</li>
            <li>{webT("settings.account.deleteRemovedRelayEntitlement")}</li>
            <li>{webT("settings.account.deleteRemovedPushAndBinding")}</li>
            <li>{webT("settings.account.deleteRemovedOfflineNote")}</li>
          </ul>
        </div>

        <div data-account-delete-local-kept="" style={SUBTLE_BOX_STYLE}>
          <div style={text(12, INK, 600)}>{webT("settings.account.deleteKeptHeading")}</div>
          <ul style={LIST_STYLE}>
            <li>{webT("settings.account.deleteKeptProjects")}</li>
            <li>{webT("settings.account.deleteKeptThreads")}</li>
          </ul>
        </div>

        {hasActiveRuns ? (
          <div role="alert" data-account-delete-active-runs="" style={WARN_BOX}>
            <div style={text(12, "var(--signal-danger, var(--goat2-danger))", 600)}>
              {webT("settings.account.deleteActiveRunsTitle", { count: activeRunsCount ?? 0 })}
            </div>
            <div style={text(12, MUTED)}>
              {webT("settings.account.deleteActiveRunsDetail")}
            </div>
          </div>
        ) : null}

        <label style={CHECKBOX_ROW}>
          <input
            type="checkbox"
            data-account-delete-ack=""
            checked={acknowledged}
            disabled={busy || inFlight}
            onChange={(e) => setAcknowledged(e.target.checked)}
            style={{ marginTop: 2 }}
          />
          <span>{webT("settings.account.deleteAckLabel")}</span>
        </label>

        {requireEmail ? (
          <div style={FIELD_STACK}>
            <label htmlFor={emailInputId} style={text(12, INK, 500)}>
              {webT("settings.account.deleteConfirmEmailLabel", { email: trimmedExpectedEmail })}
            </label>
            <input
              id={emailInputId}
              type="email"
              autoComplete="off"
              spellCheck={false}
              data-account-delete-email-input=""
              value={typedEmail}
              disabled={busy || inFlight}
              placeholder={trimmedExpectedEmail}
              onChange={(e) => setTypedEmail(e.target.value)}
              style={{ ...INPUT_STYLE, width: "100%" }}
            />
          </div>
        ) : null}

        <div style={FIELD_STACK}>
          <label htmlFor={phraseInputId} style={text(12, INK, 500)}>
            <span>{webT("settings.account.deleteConfirmPhraseLabel")} </span>
            <span style={PHRASE_CHIP}>{DELETE_ACCOUNT_CONFIRM_PHRASE}</span>
          </label>
          <input
            id={phraseInputId}
            type="text"
            autoComplete="off"
            spellCheck={false}
            data-account-delete-phrase-input=""
            value={typedPhrase}
            disabled={busy || inFlight}
            placeholder={DELETE_ACCOUNT_CONFIRM_PHRASE}
            onChange={(e) => setTypedPhrase(e.target.value)}
            style={{ ...INPUT_STYLE, ...MONO_TEXT, width: "100%" }}
          />
        </div>

        {inFlight ? (
          <div role="status" data-account-delete-inflight="" style={SUBTLE_BOX_STYLE}>
            <span style={text(12, INK, 500)}>{webT("settings.account.deletionInFlightDetail")}</span>
          </div>
        ) : null}

        {steps.length > 0 && !inFlight ? (
          <div data-account-delete-dialog-steps="" style={SUBTLE_BOX_STYLE}>
            <div style={text(12, INK, 600)}>{webT("settings.account.deletionStepsTitle")}</div>
            {steps.map((step) => (
              <div
                key={step.step}
                style={{ display: "flex", justifyContent: "space-between", gap: 8 }}
              >
                <span style={{ ...text(12, INK), ...MONO_TEXT }}>{step.step}</span>
                <span
                  style={text(
                    12,
                    step.status === "failed"
                      ? "var(--signal-danger, var(--goat2-danger))"
                      : MUTED,
                  )}
                >
                  {step.detail ? `${step.status} · ${step.detail}` : step.status}
                </span>
              </div>
            ))}
          </div>
        ) : null}

        {error ? (
          <div role="alert" data-account-delete-error="" style={WARN_BOX}>
            <span style={text(12, "var(--signal-danger, var(--goat2-danger))")}>{error}</span>
          </div>
        ) : null}

        <div style={FOOTER_ROW}>
          <button
            type="button"
            data-account-delete-cancel=""
            disabled={busy}
            onClick={onClose}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {webT("settings.account.cancelAction")}
          </button>
          <button
            type="button"
            data-account-delete-submit=""
            disabled={!canSubmit}
            onClick={handleSubmit}
            style={{ ...DANGER_SUBMIT_BUTTON, ...disabledStyle(!canSubmit) }}
          >
            <TrashSvg />
            <span>
              {busy
                ? webT("settings.account.deletingAccountAction")
                : inFlight
                  ? webT("settings.account.checkingDeletionStatusAction")
                  : webT(
                      retryMode
                        ? "settings.account.retryDeletionAction"
                        : "settings.account.deleteAccountConfirmAction",
                    )}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}
