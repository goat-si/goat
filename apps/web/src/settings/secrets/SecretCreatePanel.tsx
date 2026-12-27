import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT } from "../../i18n/index.ts";
import { useProtectedSecret } from "../../lib/useProtectedSecret.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { useContext, useEffect, useId, useRef, useState, type CSSProperties, type FormEvent } from "react";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { consumeEscape, ESCAPE_OWNER_SELECTOR, isNonBlockingOverlay, MODAL_SELECTOR } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
} from "../projects/styles.tsx";
import type { SecretsCopy } from "./copy.ts";
import { ForgetSecretValueOnFailure } from "./forgetOnFailure.ts";
import {
  SECRET_SCOPES,
  validateSecretDomain,
  validateSecretName,
  type CreateSecretInput,
  type SecretScope,
  type SecretsMutationResult,
  type SecretEntry,
} from "./types.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { keptPlace, unlessChanged, useKeptText } from "../../ui-state/keptText.ts";

const FORM_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
  gap: 12,
};

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

const ERROR_TEXT: CSSProperties = {
  ...text(12, "var(--goat2-danger, #D83A3A)"),
};

export interface SecretCreatePanelProps {
  readonly copy: SecretsCopy;
  readonly onSubmit: (input: CreateSecretInput) => Promise<SecretsMutationResult<SecretEntry>>;
  readonly onCancel: () => void;
  readonly machineId?: string | undefined;
}

/** What names the secret. Its value is not in here: that one is never kept outside the open form. */
interface SecretLabels { readonly name: string; readonly scope: SecretScope; readonly domain: string; readonly description: string }
const NO_LABELS: SecretLabels = { name: "", scope: "global", domain: "", description: "" };

export function SecretCreatePanel({ copy, onSubmit, onCancel, machineId }: SecretCreatePanelProps) {
  const imeForm = useImeSafeFormProps();
  const forgetOnFailure = useContext(ForgetSecretValueOnFailure);
  const webT = useWebT();
  const protectedSecret = useProtectedSecret({ active: true });
  const idPrefix = useId();
  const nameId = `${idPrefix}-name`;
  const scopeId = `${idPrefix}-scope`;
  const domainId = `${idPrefix}-domain`;
  const descId = `${idPrefix}-desc`;
  const valueId = `${idPrefix}-value`;

  const [labels, setLabels] = useKeptText<SecretLabels>(keptPlace("new-secret", machineId));
  const { name, scope, domain, description } = labels ?? NO_LABELS;
  const write = (patch: Partial<SecretLabels>) => setLabels((current) => ({ ...(current ?? NO_LABELS), ...patch }));
  const valueInputRef = useRef<HTMLInputElement | null>(null);
  const panelRef = useRef<HTMLElement | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const onCancelRef = useLatestRef(onCancel);

  const [nameError, setNameError] = useState<string | null>(null);
  const [domainError, setDomainError] = useState<string | null>(null);
  const [valueError, setValueError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  const clearSecretInput = () => {
    protectedSecret.mask();
    if (valueInputRef.current) {
      valueInputRef.current.value = "";
    }
  };

  // oxlint-disable-next-line goat/react-effect-budget -- scrub uncontrolled password DOM value on unmount and close on IME-safe Escape
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      const root = panelRef.current;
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
      if (submittingRef.current) return;
      clearSecretInput();
      onCancelRef.current();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      clearSecretInput();
    };
  }, []);

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting || submittingRef.current) return;

    const rawValue = valueInputRef.current?.value ?? "";
    const nameErrCode = validateSecretName(name);
    const nextNameError = nameErrCode ? copy.nameValidation[nameErrCode] : null;
    const nextDomainError = validateSecretDomain(domain) ? null : copy.domainInvalidError;
    const nextValueError = rawValue.trim().length === 0 ? copy.valueRequiredError : null;

    setNameError(nextNameError);
    setDomainError(nextDomainError);
    setValueError(nextValueError);
    setFormError(null);

    if (nextNameError || nextDomainError || nextValueError) {
      return;
    }

    submittingRef.current = true;
    setSubmitting(true);
    await (async () => {
      try {
        const trimmedDomain = domain.trim();
        const trimmedDesc = description.trim();
        const result = await onSubmit({
          name: name.trim(),
          scope,
          ...(trimmedDomain.length > 0 ? { domain: trimmedDomain } : {}),
          ...(trimmedDesc.length > 0 ? { description: trimmedDesc } : {}),
          value: rawValue,
        });
        if (result.ok) {
          // Clear write-only secret material immediately from the uncontrolled DOM input after saving.
          clearSecretInput();
          setLabels(unlessChanged(labels));
          setFormError(null);
        } else {
          if (forgetOnFailure) clearSecretInput();
          setFormError(result.message || copy.genericSaveError);
        }
      } catch {
        if (forgetOnFailure) clearSecretInput();
        setFormError(copy.genericSaveError);
      }
    })().finally(() => {
      submittingRef.current = false;
      setSubmitting(false);
    });
  };

  return (
    <section ref={panelRef} role="dialog" aria-label={copy.createTitle} style={CARD_STYLE}>
      <CardHeader title={copy.createTitle} description={copy.createSubtitle} />
      <form {...imeForm} onSubmit={(event) => void handleSubmit(event)} noValidate style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div style={FORM_GRID}>
          <div style={FIELD_STYLE}>
            <label htmlFor={nameId} style={text(12, INK, 500)}>
              {copy.nameLabel}
            </label>
            <input
              id={nameId}
              name="secretName"
              type="text"
              autoComplete="off"
              spellCheck={false}
              value={name}
              disabled={submitting}
              placeholder={copy.namePlaceholder}
              aria-invalid={nameError !== null}
              aria-describedby={nameError ? `${nameId}-err` : `${nameId}-hint`}
              onChange={(event) => {
                write({ name: event.target.value });
                if (nameError) setNameError(null);
              }}
              style={INPUT_STYLE}
            />
            {nameError ? (
              <div id={`${nameId}-err`} role="alert" style={ERROR_TEXT}>
                {nameError}
              </div>
            ) : (
              <div id={`${nameId}-hint`} style={text(12, MUTED)}>
                {copy.nameHint}
              </div>
            )}
          </div>

          <div style={FIELD_STYLE}>
            <label htmlFor={scopeId} style={text(12, INK, 500)}>
              {copy.scopeLabel}
            </label>
            <select
              className="goat2-select"
              id={scopeId}
              name="secretScope"
              value={scope}
              disabled={submitting}
              onChange={(event) => write({ scope: event.target.value as SecretScope })}
              style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
            >
              {SECRET_SCOPES.map((item) => (
                <option key={item} value={item}>
                  {copy.scopes[item]}
                </option>
              ))}
            </select>
          </div>

          <div style={FIELD_STYLE}>
            <label htmlFor={domainId} style={text(12, INK, 500)}>
              {copy.domainLabel}
            </label>
            <input
              id={domainId}
              name="secretDomain"
              type="text"
              autoComplete="off"
              spellCheck={false}
              value={domain}
              disabled={submitting}
              placeholder={copy.domainPlaceholder}
              aria-invalid={domainError !== null}
              aria-describedby={domainError ? `${domainId}-err` : undefined}
              onChange={(event) => {
                write({ domain: event.target.value });
                if (domainError) setDomainError(null);
              }}
              style={INPUT_STYLE}
            />
            {domainError ? (
              <div id={`${domainId}-err`} role="alert" style={ERROR_TEXT}>
                {domainError}
              </div>
            ) : null}
          </div>

          <div style={FIELD_STYLE}>
            <label htmlFor={descId} style={text(12, INK, 500)}>
              {copy.descriptionLabel}
            </label>
            <input
              id={descId}
              name="secretDescription"
              type="text"
              autoComplete="off"
              value={description}
              disabled={submitting}
              placeholder={copy.descriptionPlaceholder}
              onChange={(event) => write({ description: event.target.value })}
              style={INPUT_STYLE}
            />
          </div>
        </div>

        <div style={FIELD_STYLE}>
          <label htmlFor={valueId} style={text(12, INK, 500)}>
            {copy.valueLabel}
          </label>
          <div
            onBlur={(event) => {
              if (
                protectedSecret.revealed &&
                !event.currentTarget.contains(event.relatedTarget as Node | null)
              ) {
                protectedSecret.mask();
              }
            }}
            style={{ display: "flex", alignItems: "center", gap: 8 }}
          >
            <input
              ref={valueInputRef}
              id={valueId}
              name="secretValue"
              type={protectedSecret.revealed ? "text" : "password"}
              autoComplete="new-password"
              spellCheck={false}
              data-secret-input=""
              data-protected-secret={protectedSecret.phase}
              disabled={submitting}
              placeholder={copy.valuePlaceholder}
              aria-invalid={valueError !== null}
              aria-describedby={valueError ? `${valueId}-err` : `${valueId}-hint`}
              onCopy={(event) => event.preventDefault()}
              onCut={(event) => event.preventDefault()}
              onInput={() => {
                if (valueError) setValueError(null);
              }}
              style={{ ...INPUT_STYLE, flex: "1 1 200px", minWidth: 0 }}
            />
            <button
              type="button"
              data-secret-btn="secondary"
              data-protected-arming={!protectedSecret.revealed && !protectedSecret.armed ? "true" : undefined}
              aria-label={protectedSecret.revealed ? webT("secret.action.hideSecretAria") : webT("secret.action.showSecretAria")}
              aria-pressed={protectedSecret.revealed}
              disabled={submitting || (!protectedSecret.revealed && !protectedSecret.armed)}
              onClick={protectedSecret.toggleReveal}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(submitting || (!protectedSecret.revealed && !protectedSecret.armed)) }}
            >
              {protectedSecret.revealed ? webT("secret.action.hide") : webT("secret.action.show")}
            </button>
          </div>
          {protectedSecret.revealed ? (
            <div data-protected-auto-hide="" style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
              {webT("secret.status.autoHide", { seconds: protectedSecret.remainingAutoHideSeconds })}
            </div>
          ) : null}
          {valueError ? (
            <div id={`${valueId}-err`} role="alert" style={ERROR_TEXT}>
              {valueError}
            </div>
          ) : (
            <div id={`${valueId}-hint`} style={text(12, FAINT)}>
              {copy.valueWriteOnlyHint}
            </div>
          )}
        </div>

        {formError ? (
          <div
            role="alert"
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-danger-border, #F2C9C9)",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              padding: "8px 10px",
              ...ERROR_TEXT,
            }}
          >
            <HostErrorText message={formError} />
          </div>
        ) : null}

        <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 8 }}>
          <button
            type="button"
            data-secret-btn="secondary"
            disabled={submitting}
            onClick={() => {
              clearSecretInput();
              setLabels(undefined);
              onCancel();
            }}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(submitting) }}
          >
            {copy.cancelButton}
          </button>
          <button
            type="submit"
            disabled={submitting}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(submitting) }}
          >
            {submitting ? copy.savingSecretButton : copy.saveSecretButton}
          </button>
        </div>
      </form>
    </section>
  );
}
