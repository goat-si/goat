import { CardPreview } from "../../CardPreview.tsx";
import { useContext, useEffect, useId, useRef, useState, type CSSProperties, type FormEvent } from "react";
import { useWebT, type WebLocale } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useProtectedSecret } from "../../lib/useProtectedSecret.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { consumeEscape, ESCAPE_OWNER_SELECTOR, isNonBlockingOverlay, MODAL_SELECTOR } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import {
  CARD_STYLE,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";
import { getScopeLabel, type SecretsCopy } from "./copy.ts";
import { ForgetSecretValueOnFailure } from "./forgetOnFailure.ts";
import {
  formatSecretTimestamp,
  MASKED_SECRET_DISPLAY,
  type SecretEntry,
  type SecretsMutationResult,
} from "./types.ts";

const TABULAR_META: CSSProperties = {
  ...text(12, MUTED),
  fontVariantNumeric: "tabular-nums",
};

const QUIET_ROW_BUTTON: CSSProperties = {
  backgroundColor: "transparent",
  border: "1px solid transparent",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "4px 8px",
  flexShrink: 0,
  ...text(12, MUTED, 500),
};

const DANGER_BUTTON: CSSProperties = {
  ...SECONDARY_BUTTON,
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  color: "var(--goat2-danger, #B51D2B)",
};

const QUIET_DANGER_BUTTON: CSSProperties = {
  ...QUIET_ROW_BUTTON,
  color: "var(--goat2-danger, #B51D2B)",
};

const MASK_CHIP: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  padding: "2px 4px",
  userSelect: "none",
  WebkitUserSelect: "none",
  ...MONO_TEXT,
  ...text(12, FAINT),
  letterSpacing: "0.08em",
};

export interface SecretRowCardProps {
  readonly entry: SecretEntry;
  readonly locale: WebLocale;
  readonly copy: SecretsCopy;
  readonly onRotate: (id: string, value: string) => Promise<SecretsMutationResult<SecretEntry>>;
  readonly onRevoke: (id: string) => Promise<SecretsMutationResult>;
}

export function SecretRowCard({ entry, locale, copy, onRotate, onRevoke }: SecretRowCardProps) {
  const forgetOnFailure = useContext(ForgetSecretValueOnFailure);
  const webT = useWebT();
  const idPrefix = useId();
  const rotateInputId = `${idPrefix}-rotate`;

  const [rotatingOpen, setRotatingOpen] = useState(false);
  const protectedRotate = useProtectedSecret({ active: rotatingOpen });
  const imeRotateForm = useImeSafeFormProps({
    onBlur(event) {
      if (
        protectedRotate.revealed &&
        !event.currentTarget.contains(event.relatedTarget as Node | null)
      ) {
        protectedRotate.mask();
      }
    },
  });
  const rotateInputRef = useRef<HTMLInputElement | null>(null);
  const rotatePanelRef = useRef<HTMLFormElement | null>(null);
  const revokePanelRef = useRef<HTMLDivElement | null>(null);
  const rotateTriggerRef = useRef<HTMLButtonElement | null>(null);
  const revokeTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [rotatePending, setRotatePending] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);

  const [confirmingRevoke, setConfirmingRevoke] = useState(false);
  const [revokePending, setRevokePending] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const inFlightRef = useRef(false);

  const clearRotateInput = () => {
    protectedRotate.mask();
    if (rotateInputRef.current) {
      rotateInputRef.current.value = "";
    }
  };

  // oxlint-disable-next-line goat/react-effect-budget -- scrub uncontrolled rotation password DOM value on unmount
  useEffect(() => clearRotateInput, []);

  // oxlint-disable-next-line goat/react-effect-budget -- dismiss inline rotate/revoke confirmation on IME-safe Escape with buffer scrub and trigger focus restore
  useEffect(() => {
    if (!rotatingOpen && !confirmingRevoke) return;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      const root = rotatingOpen ? rotatePanelRef.current : revokePanelRef.current;
      if (root) {
        const target = event.target instanceof Node ? event.target : null;
        if (target && !root.contains(target)) {
          for (const el of document.querySelectorAll(ESCAPE_OWNER_SELECTOR)) {
            if (!isNonBlockingOverlay(el) && el !== root && !root.contains(el) && el.contains(target)) return;
          }
          for (const el of document.querySelectorAll(MODAL_SELECTOR)) {
            if (!isNonBlockingOverlay(el) && el !== root && !root.contains(el) && el.getAttribute("aria-modal") === "true") return;
          }
        }
        for (const el of root.querySelectorAll(ESCAPE_OWNER_SELECTOR)) {
          if (!isNonBlockingOverlay(el)) return;
        }
      }
      consumeEscape(event);
      if (inFlightRef.current) return;
      if (rotatingOpen) {
        clearRotateInput();
        setRotateError(null);
        setRotatingOpen(false);
        rotateTriggerRef.current?.focus();
      } else if (confirmingRevoke) {
        setConfirmingRevoke(false);
        setRevokeError(null);
        revokeTriggerRef.current?.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [rotatingOpen, confirmingRevoke]);

  const handleOpenRotate = () => {
    setConfirmingRevoke(false);
    setRevokeError(null);
    setRotateError(null);
    clearRotateInput();
    setRotatingOpen(true);
  };

  const handleCloseRotate = () => {
    clearRotateInput();
    setRotateError(null);
    setRotatingOpen(false);
  };

  const handleSubmitRotate = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (rotatePending || inFlightRef.current) return;
    const rawValue = rotateInputRef.current?.value ?? "";
    if (rawValue.trim().length === 0) {
      setRotateError(copy.valueRequiredError);
      return;
    }
    inFlightRef.current = true;
    setRotatePending(true);
    setRotateError(null);
    await (async () => {
      try {
        const result = await onRotate(entry.id, rawValue);
        if (result.ok) {
          clearRotateInput();
          setRotatingOpen(false);
        } else {
          if (forgetOnFailure) clearRotateInput();
          setRotateError(result.message || copy.genericRotateError);
        }
      } catch {
        if (forgetOnFailure) clearRotateInput();
        setRotateError(copy.genericRotateError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setRotatePending(false);
    });
  };

  const handleConfirmRevoke = async () => {
    if (revokePending || inFlightRef.current) return;
    inFlightRef.current = true;
    setRevokePending(true);
    setRevokeError(null);
    await (async () => {
      try {
        const result = await onRevoke(entry.id);
        if (!result.ok) {
          setRevokeError(result.message || copy.genericRevokeError);
        }
      } catch {
        setRevokeError(copy.genericRevokeError);
      }
    })().finally(() => {
      inFlightRef.current = false;
      setRevokePending(false);
    });
  };

  const sourceLabel = entry.providerHint
    ? `${copy.sources[entry.source]} · ${entry.providerHint}`
    : copy.sources[entry.source];

  return (
    <article
      aria-label={entry.name}
      data-secret-row={entry.id}
      style={{
        ...CARD_STYLE,
        padding: "14px 16px",
        gap: 8,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ flex: "1 1 280px", minWidth: 0, display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={{ display: "flex", alignItems: "baseline", gap: 8, flexWrap: "wrap" }}>
            <span style={{ ...text(14, INK, 600), ...MONO_TEXT }}>{entry.name}</span>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap", ...text(12, MUTED) }}>
              <span style={{ color: INK, fontWeight: 500 }}>{getScopeLabel(copy, entry.scope)}</span>
              <span aria-hidden="true" style={{ color: FAINT }}>·</span>
              <span>{sourceLabel}</span>
              {entry.projectTitle ? (
                <>
                  <span aria-hidden="true" style={{ color: FAINT }}>·</span>
                  <span>{entry.projectTitle}</span>
                </>
              ) : null}
            </span>
          </div>

          {entry.description ? (
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}><CardPreview text={entry.description} /></p>
          ) : null}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0, flexWrap: "wrap" }}>
          <span
            aria-label={copy.maskLabel}
            data-secret-mask={entry.id}
            data-protected-secret="masked"
            onCopy={(event) => event.preventDefault()}
            onCut={(event) => event.preventDefault()}
            style={MASK_CHIP}
          >
            {MASKED_SECRET_DISPLAY}
          </span>
          <button
            ref={rotateTriggerRef}
            type="button"
            data-secret-btn="secondary"
            disabled={rotatePending || revokePending}
            onClick={rotatingOpen ? handleCloseRotate : handleOpenRotate}
            style={{ ...QUIET_ROW_BUTTON, ...disabledStyle(rotatePending || revokePending) }}
          >
            {copy.rotateButton}
          </button>
          <button
            ref={revokeTriggerRef}
            type="button"
            data-secret-btn="danger"
            disabled={rotatePending || revokePending}
            onClick={() => {
              clearRotateInput();
              setRotatingOpen(false);
              setRotateError(null);
              setRevokeError(null);
              setConfirmingRevoke((prev) => !prev);
            }}
            style={{ ...QUIET_DANGER_BUTTON, ...disabledStyle(rotatePending || revokePending) }}
          >
            {copy.revokeButton}
          </button>
        </div>
      </div>

      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          gap: "4px 10px",
          paddingTop: 6,
          borderTop: `1px solid ${LINE}`,
          ...TABULAR_META,
        }}
      >
        <span style={{ display: "inline-flex", alignItems: "center", gap: 4, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.domainMetaLabel}:</span>
          <span style={{ ...text(12, entry.domain ? INK : MUTED), ...MONO_TEXT }}>
            {entry.domain ?? "*"}
          </span>
        </span>
        <span aria-hidden="true" style={{ color: FAINT }}>·</span>
        <span>
          <span style={text(12, FAINT, 500)}>{copy.createdLabel}: </span>
          {formatSecretTimestamp(entry.createdAt, locale)}
        </span>
        <span aria-hidden="true" style={{ color: FAINT }}>·</span>
        <span>
          <span style={text(12, FAINT, 500)}>{copy.rotatedLabel}: </span>
          {entry.rotatedAt
            ? formatSecretTimestamp(entry.rotatedAt, locale)
            : copy.notRotatedLabel}
        </span>
      </div>

      {rotatingOpen ? (
        <form
          ref={rotatePanelRef}
          role="dialog"
          aria-label={copy.rotateInputLabel}
          {...imeRotateForm}
          onSubmit={(event) => void handleSubmitRotate(event)}
          noValidate
          style={{ ...SUBTLE_BOX_STYLE, marginTop: 2 }}
        >
          <label htmlFor={rotateInputId} style={text(12, INK, 500)}>
            {copy.rotateInputLabel}
          </label>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <input
              ref={rotateInputRef}
              id={rotateInputId}
              name="rotateSecretValue"
              type={protectedRotate.revealed ? "text" : "password"}
              autoComplete="new-password"
              spellCheck={false}
              data-secret-rotate-input={entry.id}
              data-protected-secret={protectedRotate.phase}
              disabled={rotatePending}
              placeholder={copy.rotateInputPlaceholder}
              aria-invalid={rotateError !== null}
              onCopy={(event) => event.preventDefault()}
              onCut={(event) => event.preventDefault()}
              onInput={() => {
                if (rotateError) setRotateError(null);
              }}
              style={{ ...INPUT_STYLE, flex: "1 1 240px", minWidth: 0 }}
            />
            <button
              type="button"
              data-secret-btn="secondary"
              data-protected-arming={!protectedRotate.revealed && !protectedRotate.armed ? "true" : undefined}
              aria-label={protectedRotate.revealed ? webT("secret.action.hideSecretAria") : webT("secret.action.showSecretAria")}
              aria-pressed={protectedRotate.revealed}
              disabled={rotatePending || (!protectedRotate.revealed && !protectedRotate.armed)}
              onClick={protectedRotate.toggleReveal}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(rotatePending || (!protectedRotate.revealed && !protectedRotate.armed)) }}
            >
              {protectedRotate.revealed ? webT("secret.action.hide") : webT("secret.action.show")}
            </button>
            <button
              type="submit"
              disabled={rotatePending}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(rotatePending) }}
            >
              {rotatePending ? copy.savingRotationButton : copy.saveRotationButton}
            </button>
            <button
              type="button"
              data-secret-btn="secondary"
              disabled={rotatePending}
              onClick={handleCloseRotate}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(rotatePending) }}
            >
              {copy.cancelButton}
            </button>
          </div>
          {rotateError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={rotateError} />
            </div>
          ) : null}
        </form>
      ) : null}

      {confirmingRevoke ? (
        <div
          ref={revokePanelRef}
          role="alertdialog"
          aria-label={copy.confirmRevokeButton}
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-danger-border, #F2C9C9)",
            marginTop: 2,
          }}
        >
          <div style={{ ...text(12, INK), maxWidth: "65ch" }}>
            {copy.revokeConfirmPrompt(entry.name)}
          </div>
          {revokeError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={revokeError} />
            </div>
          ) : null}
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-secret-btn="danger"
              disabled={revokePending}
              onClick={() => void handleConfirmRevoke()}
              style={{ ...DANGER_BUTTON, ...disabledStyle(revokePending) }}
            >
              {revokePending ? copy.revokingButton : copy.confirmRevokeButton}
            </button>
            <button
              type="button"
              data-secret-btn="secondary"
              disabled={revokePending}
              onClick={() => {
                setConfirmingRevoke(false);
                setRevokeError(null);
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(revokePending) }}
            >
              {copy.cancelButton}
            </button>
          </div>
        </div>
      ) : null}
    </article>
  );
}
