// The address and credential of one webhook routine. A signed preset can only replace its write-only signing secret; a
// token preset copies its Bearer header and rotates its token.
import { useState, type CSSProperties } from "react";
import { CardPreview } from "../../CardPreview.tsx";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { disabledStyle, INPUT_STYLE, MONO_TEXT, SECONDARY_BUTTON } from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import { shownWebhookUrl, usePublicWebhookBase } from "./publicWebhookBase.ts";
import type { RoutineEntry, RoutinesMutationResult, RoutineWebhookSchedule } from "./types.ts";
import type { WebhookPanelActions } from "./useWebhookPanelActions.ts";
import { generateWebhookSigningSecret, isSignedWebhookPreset, isValidStandardWebhooksSecret } from "./webhookHostCodec.ts";
import { CheckIcon, CopyIcon, RotateIcon } from "./WebhookIcons.tsx";
import {
  formatBearerAuthHeader,
  maskWebhookSecret,
  maskWebhookUrl,
  type WebhookPresetId,
  type WebhookSecretRotateResult,
} from "./webhookPresets.ts";

const CREDENTIAL_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 8,
  flexWrap: "wrap",
};

const CODE_CHIP_STYLE: CSSProperties = {
  ...MONO_TEXT,
  ...text(12, INK),
  backgroundColor: "var(--surface-well)",
  border: "var(--hairline-width, 1px) solid var(--border-subtle)",
  borderRadius: "var(--radius-mark)",
  padding: "4px 8px",
  minWidth: 0,
  flex: "1 1 220px",
};

export const WEBHOOK_BUTTON: CSSProperties = {
  ...SECONDARY_BUTTON,
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
};

const FORM_REGION: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 8,
  padding: "8px 10px",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  backgroundColor: "var(--surface-code-well)",
};

function CopyButton({
  copied,
  label,
  copiedLabel,
  disabled,
  onCopy,
  ...marker
}: {
  readonly copied: boolean;
  readonly label: string;
  readonly copiedLabel: string;
  readonly disabled?: boolean;
  readonly onCopy: () => void;
  readonly "data-webhook-copy"?: "url" | "secret" | "bearer";
  readonly "data-webhook-replace-secret-copy"?: "";
}) {
  return (
    <button
      type="button"
      data-routine-btn="secondary"
      {...marker}
      disabled={disabled}
      onClick={onCopy}
      style={{ ...WEBHOOK_BUTTON, ...disabledStyle(disabled) }}
    >
      {copied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
      <span>{copied ? copiedLabel : label}</span>
    </button>
  );
}

function SignedSecretSection({
  routineId,
  presetId,
  copy,
  disabled,
  actions,
  rawSecret,
  maskedSecret,
  onReplaceSigningSecret,
}: {
  readonly routineId: string;
  readonly presetId: WebhookPresetId;
  readonly copy: RoutinesCopy;
  readonly disabled: boolean;
  readonly actions: WebhookPanelActions;
  readonly rawSecret: string | null;
  readonly maskedSecret: string | null;
  readonly onReplaceSigningSecret?:
    | ((id: string, secret: string) => Promise<RoutinesMutationResult<RoutineEntry>>)
    | undefined;
}) {
  const [replacingSecret, setReplacingSecret] = useState(false);
  const [replacementSecret, setReplacementSecret] = useState("");
  const [replacementError, setReplacementError] = useState<string | null>(null);
  const { copiedTarget, copyValue, clearError, run, setNotice } = actions;
  const replacePending = actions.pending === "replace";

  const submitReplacement = () => {
    if (!onReplaceSigningSecret || disabled) return;
    const trimmed = replacementSecret.trim();
    void run("replace", {
      validate: () => {
        if (trimmed.length === 0) {
          setReplacementError(copy.webhook.signingSecretRequiredError);
          return false;
        }
        if (presetId === "standard_webhooks" && !isValidStandardWebhooksSecret(trimmed)) {
          setReplacementError(copy.webhook.signingSecretBase64Error);
          return false;
        }
        setReplacementError(null);
        return true;
      },
      request: () => onReplaceSigningSecret(routineId, trimmed),
      failureMessage: copy.webhook.replaceSecretError,
      onSuccess: () => {
        setReplacementSecret("");
        setReplacingSecret(false);
        setNotice(copy.webhook.replaceSecretSuccessNotice);
      },
    });
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      <span style={text(12, FAINT, 500)}>{copy.webhook.secretLabel}</span>
      <div style={CREDENTIAL_ROW}>
        <div data-webhook-secret-preview={routineId} style={CODE_CHIP_STYLE}>
          {maskedSecret ?? copy.webhook.secretWriteOnlyStored}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          {rawSecret ? (
            <CopyButton
              data-webhook-copy="secret"
              copied={copiedTarget === "secret"}
              label={copy.webhook.copySecretButton}
              copiedLabel={copy.webhook.copiedButton}
              onCopy={() => void copyValue("secret", rawSecret)}
            />
          ) : null}
          {onReplaceSigningSecret ? (
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-replace-secret=""
              disabled={disabled || replacePending}
              onClick={() => {
                clearError();
                setReplacementError(null);
                setReplacingSecret((open) => {
                  if (open) setReplacementSecret("");
                  return !open;
                });
              }}
              style={{ ...WEBHOOK_BUTTON, ...disabledStyle(disabled || replacePending) }}
            >
              <RotateIcon size={13} />
              <span>
                {replacePending
                  ? copy.webhook.replacingSecretButton
                  : copy.webhook.replaceSecretButton}
              </span>
            </button>
          ) : null}
        </div>
      </div>
      {replacingSecret ? (
        <div
          role="region"
          aria-label={copy.webhook.replaceSecretButton}
          data-webhook-replace-secret-form=""
          style={FORM_REGION}
        >
          <span style={{ ...text(12, INK), maxWidth: "65ch" }}>
            {copy.webhook.replaceSecretConfirm}
          </span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <input
              type="password"
              autoComplete="new-password"
              spellCheck={false}
              data-webhook-replace-secret-input=""
              aria-label={copy.webhook.signingSecretInputLabel}
              aria-invalid={replacementError !== null}
              placeholder={
                presetId === "standard_webhooks"
                  ? copy.webhook.signingSecretSvixPlaceholder
                  : copy.webhook.signingSecretPlaceholder
              }
              value={replacementSecret}
              disabled={replacePending}
              onChange={(event) => {
                setReplacementSecret(event.target.value);
                if (replacementError) setReplacementError(null);
              }}
              style={{ ...INPUT_STYLE, flex: "1 1 200px", minWidth: 0 }}
            />
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-replace-secret-generate=""
              disabled={replacePending}
              onClick={() => {
                const generated = generateWebhookSigningSecret(presetId);
                if (generated === null) {
                  setReplacementError(copy.webhook.generateSecretUnavailable);
                  return;
                }
                setReplacementSecret(generated);
                setReplacementError(null);
              }}
              style={{ ...WEBHOOK_BUTTON, ...disabledStyle(replacePending) }}
            >
              <RotateIcon size={13} />
              <span>{copy.webhook.generateSecretButton}</span>
            </button>
            <CopyButton
              data-webhook-replace-secret-copy=""
              copied={copiedTarget === "draft-secret"}
              label={copy.webhook.copySecretButton}
              copiedLabel={copy.webhook.copiedButton}
              disabled={replacePending || replacementSecret.trim().length === 0}
              onCopy={() => void copyValue("draft-secret", replacementSecret.trim() || null)}
            />
          </div>
          {replacementError ? (
            <div role="alert" style={text(12, "var(--signal-danger, var(--goat2-danger))")}>
              {replacementError}
            </div>
          ) : null}
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-replace-secret-save=""
              disabled={replacePending}
              onClick={submitReplacement}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(replacePending) }}
            >
              {replacePending
                ? copy.webhook.replacingSecretButton
                : copy.webhook.saveSecretButton}
            </button>
            <button
              type="button"
              data-routine-btn="secondary"
              disabled={replacePending}
              onClick={() => {
                setReplacementSecret("");
                setReplacementError(null);
                setReplacingSecret(false);
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(replacePending) }}
            >
              {copy.cancelButton}
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function BearerTokenSection({
  routineId,
  copy,
  disabled,
  actions,
  maskedBearerHeader,
  copyableBearerHeader,
  onRotateSecret,
}: {
  readonly routineId: string;
  readonly copy: RoutinesCopy;
  readonly disabled: boolean;
  readonly actions: WebhookPanelActions;
  readonly maskedBearerHeader: string;
  readonly copyableBearerHeader: string | null;
  readonly onRotateSecret?: ((id: string) => Promise<RoutinesMutationResult<WebhookSecretRotateResult>>) | undefined;
}) {
  const [confirmingRotate, setConfirmingRotate] = useState(false);
  const { copiedTarget, copyValue, clearError, run, setNotice } = actions;
  const rotatePending = actions.pending === "rotate";

  const confirmRotate = () => {
    if (!onRotateSecret || disabled) return;
    void run("rotate", {
      request: () => onRotateSecret(routineId),
      failureMessage: copy.webhook.rotateTokenError,
      onSuccess: () => {
        setConfirmingRotate(false);
        setNotice(copy.webhook.rotateTokenSuccessNotice);
      },
    });
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      <span style={text(12, FAINT, 500)}>{copy.webhook.bearerHeaderLabel}</span>
      <div style={CREDENTIAL_ROW}>
        <div data-webhook-bearer-preview={routineId} style={CODE_CHIP_STYLE}>
          {maskedBearerHeader}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <CopyButton
            data-webhook-copy="bearer"
            copied={copiedTarget === "bearer"}
            label={copy.webhook.copyBearerButton}
            copiedLabel={copy.webhook.copiedButton}
            disabled={!copyableBearerHeader}
            onCopy={() => void copyValue("bearer", copyableBearerHeader)}
          />
          {onRotateSecret ? (
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-rotate-token=""
              disabled={disabled || rotatePending}
              onClick={() => {
                clearError();
                setConfirmingRotate((open) => !open);
              }}
              style={{ ...WEBHOOK_BUTTON, ...disabledStyle(disabled || rotatePending) }}
            >
              <RotateIcon size={13} />
              <span>
                {rotatePending ? copy.webhook.rotatingTokenButton : copy.webhook.rotateTokenButton}
              </span>
            </button>
          ) : null}
        </div>
      </div>
      {confirmingRotate ? (
        <div
          role="region"
          aria-label={copy.webhook.confirmRotateTokenButton}
          data-webhook-rotate-confirm=""
          style={FORM_REGION}
        >
          <span style={{ ...text(12, INK), maxWidth: "65ch" }}>
            {copy.webhook.rotateTokenConfirm}
          </span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-rotate-confirm-btn=""
              disabled={rotatePending}
              onClick={confirmRotate}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(rotatePending) }}
            >
              {rotatePending
                ? copy.webhook.rotatingTokenButton
                : copy.webhook.confirmRotateTokenButton}
            </button>
            <button
              type="button"
              data-routine-btn="secondary"
              disabled={rotatePending}
              onClick={() => setConfirmingRotate(false)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(rotatePending) }}
            >
              {copy.cancelButton}
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}

export function WebhookCredentials({
  routineId,
  schedule,
  presetId,
  copy,
  disabled,
  actions,
  onRotateSecret,
  onReplaceSigningSecret,
}: {
  readonly routineId: string;
  readonly schedule: RoutineWebhookSchedule;
  readonly presetId: WebhookPresetId;
  readonly copy: RoutinesCopy;
  readonly disabled: boolean;
  readonly actions: WebhookPanelActions;
  readonly onRotateSecret?: ((id: string) => Promise<RoutinesMutationResult<WebhookSecretRotateResult>>) | undefined;
  readonly onReplaceSigningSecret?:
    | ((id: string, secret: string) => Promise<RoutinesMutationResult<RoutineEntry>>)
    | undefined;
}) {
  const { copiedTarget, copyValue } = actions;
  const isSignedMode = isSignedWebhookPreset(presetId);

  const rawSecret = schedule.secret ?? null;
  // Never repurpose an HMAC signing secret as a Bearer credential: only use an explicit bearerToken
  // (or secret strictly when the routine uses the bearer_token preset).
  const rawBearerToken = isSignedMode
    ? null
    : (schedule.bearerToken ?? (presetId === "bearer_token" ? rawSecret : null));
  const webhookUrl = shownWebhookUrl(schedule, usePublicWebhookBase());
  const maskedUrl = webhookUrl ? maskWebhookUrl(webhookUrl) : null;
  const maskedSecret = rawSecret
    ? maskWebhookSecret(rawSecret)
    : schedule.secretPreview ?? (schedule.signatureSet ? maskWebhookSecret(null) : null);
  const maskedBearerHeader = formatBearerAuthHeader(rawBearerToken, true);
  const copyableBearerHeader = rawBearerToken ? formatBearerAuthHeader(rawBearerToken, false) : null;

  return (
    <>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span style={text(12, FAINT, 500)}>{copy.webhook.urlLabel}</span>
        {webhookUrl ? (
          <div style={CREDENTIAL_ROW}>
            <div data-webhook-url={routineId} style={CODE_CHIP_STYLE}>
              <CardPreview text={maskedUrl ?? ""} />
            </div>
            <CopyButton
              data-webhook-copy="url"
              copied={copiedTarget === "url"}
              label={copy.webhook.copyUrlButton}
              copiedLabel={copy.webhook.copiedButton}
              onCopy={() => void copyValue("url", webhookUrl)}
            />
          </div>
        ) : schedule.webhookUrlUnavailableReason ? (
          <div style={{ ...text(12, MUTED), maxWidth: "65ch" }}>
            <CardPreview text={schedule.webhookUrlUnavailableReason} />
          </div>
        ) : null}
      </div>

      {isSignedMode ? (
        <SignedSecretSection
          routineId={routineId}
          presetId={presetId}
          copy={copy}
          disabled={disabled}
          actions={actions}
          rawSecret={rawSecret}
          maskedSecret={maskedSecret}
          onReplaceSigningSecret={onReplaceSigningSecret}
        />
      ) : (
        <BearerTokenSection
          routineId={routineId}
          copy={copy}
          disabled={disabled}
          actions={actions}
          maskedBearerHeader={maskedBearerHeader}
          copyableBearerHeader={copyableBearerHeader}
          onRotateSecret={onRotateSecret}
        />
      )}
    </>
  );
}
