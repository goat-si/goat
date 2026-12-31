import { useId, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { INPUT_STYLE, SECONDARY_BUTTON, SELECT_STYLE, SUBTLE_BOX_STYLE, disabledStyle } from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import {
  CheckIcon,
  CopyIcon,
  RotateIcon,
  WebhookBranchIcon,
  WebhookCodeIcon,
  WebhookHashIcon,
  WebhookKeyIcon,
  WebhookLinkIcon,
  WebhookShieldCheckIcon,
} from "./WebhookIcons.tsx";
import {
  WEBHOOK_PRESETS,
  type WebhookPresetId,
  type WebhookSignatureEncoding,
} from "./webhookPresets.ts";
import { isSignedWebhookPreset } from "./webhookHostCodec.ts";

export interface WebhookPresetPickerProps {
  readonly copy: RoutinesCopy;
  readonly selectedPreset: WebhookPresetId;
  readonly customHeader: string;
  readonly customPrefix: string;
  readonly customEncoding: WebhookSignatureEncoding;
  readonly headerError: string | null;
  readonly keepSignature?: boolean;
  readonly signingSecret: string;
  readonly signingSecretError: string | null;
  readonly disabled?: boolean;
  readonly onSelectPreset: (preset: WebhookPresetId) => void;
  readonly onCustomHeaderChange: (value: string) => void;
  readonly onCustomPrefixChange: (value: string) => void;
  readonly onCustomEncodingChange: (value: WebhookSignatureEncoding) => void;
  readonly onSigningSecretChange: (value: string) => void;
  readonly onGenerateSigningSecret: () => void;
}

const PRESET_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
  gap: 8,
};

const CUSTOM_FIELDS_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))",
  gap: 10,
};

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

function PresetIcon({ id }: { readonly id: WebhookPresetId }) {
  switch (id) {
    case "simple_url":
      return <WebhookLinkIcon size={15} />;
    case "bearer_token":
      return <WebhookKeyIcon size={15} />;
    case "github":
      return <WebhookBranchIcon size={15} />;
    case "slack":
      return <WebhookHashIcon size={15} />;
    case "standard_webhooks":
      return <WebhookShieldCheckIcon size={15} />;
    case "custom_hmac":
      return <WebhookCodeIcon size={15} />;
  }
}

export function WebhookPresetPicker({
  copy,
  selectedPreset,
  customHeader,
  customPrefix,
  customEncoding,
  headerError,
  keepSignature = false,
  signingSecret,
  signingSecretError,
  disabled = false,
  onSelectPreset,
  onCustomHeaderChange,
  onCustomPrefixChange,
  onCustomEncodingChange,
  onSigningSecretChange,
  onGenerateSigningSecret,
}: WebhookPresetPickerProps) {
  const idPrefix = useId();
  const headerId = `${idPrefix}-custom-header`;
  const prefixId = `${idPrefix}-custom-prefix`;
  const encodingId = `${idPrefix}-custom-encoding`;
  const secretId = `${idPrefix}-signing-secret`;
  const [copiedSecret, setCopiedSecret] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);

  const handleCopyDraftSecret = async () => {
    const trimmed = signingSecret.trim();
    if (!trimmed || typeof navigator === "undefined" || !navigator.clipboard?.writeText) return;
    try {
      await navigator.clipboard.writeText(trimmed);
      if (!mountedRef.current) return;
      setCopiedSecret(true);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => {
        copyTimerRef.current = null;
        setCopiedSecret(false);
      }, 1800);
    } catch {
      // Clipboard may be unavailable in restricted contexts; keep draft intact.
    }
  };

  const handlePresetKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = (index + 1) % WEBHOOK_PRESETS.length;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = (index - 1 + WEBHOOK_PRESETS.length) % WEBHOOK_PRESETS.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = WEBHOOK_PRESETS.length - 1;
    }
    if (nextIndex === null) return;
    const nextPreset = WEBHOOK_PRESETS[nextIndex];
    if (!nextPreset) return;
    event.preventDefault();
    onSelectPreset(nextPreset.id);
    const radios = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    radios?.[nextIndex]?.focus();
  };

  return (
    <div
      ref={(node) => {
        mountedRef.current = node !== null;
        return () => {
          mountedRef.current = false;
          if (copyTimerRef.current) {
            clearTimeout(copyTimerRef.current);
            copyTimerRef.current = null;
          }
        };
      }}
      style={{ display: "flex", flexDirection: "column", gap: 10 }}
    >
      <div style={FIELD_STYLE}>
        <span style={text(12, INK, 500)}>{copy.webhook.presetFieldLabel}</span>
        <div
          role="radiogroup"
          aria-label={copy.webhook.presetFieldLabel}
          data-webhook-preset-picker=""
          style={PRESET_GRID}
        >
          {WEBHOOK_PRESETS.map((preset, index) => {
            const active = selectedPreset === preset.id;
            const meta = copy.webhook.presets[preset.id];
            return (
              <button
                key={preset.id}
                type="button"
                role="radio"
                aria-checked={active}
                tabIndex={active ? 0 : -1}
                disabled={disabled}
                data-webhook-preset={preset.id}
                className="rt-webhook-preset-card"
                onKeyDown={(event) => handlePresetKeyDown(event, index)}
                onClick={() => onSelectPreset(preset.id)}
              >
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 7,
                    ...text(13, INK, active ? 600 : 500),
                  }}
                >
                  <span style={{ color: active ? INK : MUTED, flexShrink: 0 }}>
                    <PresetIcon id={preset.id} />
                  </span>
                  <span>{meta.label}</span>
                </span>
                <span style={{ ...text(12, MUTED), lineHeight: "17px" }}>{meta.description}</span>
              </button>
            );
          })}
        </div>
        <div style={text(12, FAINT)}>{copy.webhook.presetFieldHint}</div>
      </div>

      {selectedPreset === "custom_hmac" ? (
        <div data-webhook-custom-hmac="" style={SUBTLE_BOX_STYLE}>
          <div style={CUSTOM_FIELDS_GRID}>
            <div style={FIELD_STYLE}>
              <label htmlFor={headerId} style={text(12, INK, 500)}>
                {copy.webhook.customHeaderLabel}
              </label>
              <input
                id={headerId}
                name="webhookHeader"
                type="text"
                value={customHeader}
                disabled={disabled}
                placeholder={copy.webhookHeaderPlaceholder}
                aria-invalid={headerError !== null}
                aria-describedby={headerError ? `${headerId}-err` : undefined}
                onChange={(event) => onCustomHeaderChange(event.target.value)}
                style={INPUT_STYLE}
              />
              {headerError ? (
                <div
                  id={`${headerId}-err`}
                  role="alert"
                  style={text(12, "var(--signal-danger, var(--goat2-danger))")}
                >
                  {headerError}
                </div>
              ) : null}
            </div>

            <div style={FIELD_STYLE}>
              <label htmlFor={prefixId} style={text(12, INK, 500)}>
                {copy.webhook.customPrefixLabel}
              </label>
              <input
                id={prefixId}
                name="webhookSignaturePrefix"
                type="text"
                value={customPrefix}
                disabled={disabled}
                placeholder={copy.webhook.customPrefixPlaceholder}
                onChange={(event) => onCustomPrefixChange(event.target.value)}
                style={INPUT_STYLE}
              />
            </div>

            <div style={FIELD_STYLE}>
              <label htmlFor={encodingId} style={text(12, INK, 500)}>
                {copy.webhook.customEncodingLabel}
              </label>
              <select
                className="goat2-select"
                id={encodingId}
                name="webhookSignatureEncoding"
                value={customEncoding}
                disabled={disabled}
                onChange={(event) =>
                  onCustomEncodingChange(event.target.value === "base64" ? "base64" : "hex")
                }
                style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}
              >
                <option value="hex">{copy.webhook.encodingHex}</option>
                <option value="base64">{copy.webhook.encodingBase64}</option>
              </select>
            </div>
          </div>
        </div>
      ) : null}

      {!keepSignature && isSignedWebhookPreset(selectedPreset) ? (
        <div data-webhook-signing-secret-section="" style={SUBTLE_BOX_STYLE}>
          <div style={FIELD_STYLE}>
            <label htmlFor={secretId} style={text(12, INK, 500)}>
              {copy.webhook.signingSecretInputLabel}
            </label>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <input
                id={secretId}
                name="webhookSigningSecret"
                data-webhook-signing-secret-input=""
                type="password"
                autoComplete="new-password"
                spellCheck={false}
                value={signingSecret}
                disabled={disabled}
                placeholder={
                  selectedPreset === "standard_webhooks"
                    ? copy.webhook.signingSecretSvixPlaceholder
                    : copy.webhook.signingSecretPlaceholder
                }
                aria-invalid={signingSecretError !== null}
                aria-describedby={signingSecretError ? `${secretId}-err` : `${secretId}-hint`}
                onChange={(event) => onSigningSecretChange(event.target.value)}
                style={{ ...INPUT_STYLE, flex: "1 1 220px", minWidth: 0 }}
              />
              <button
                type="button"
                data-routine-btn="secondary"
                data-webhook-generate-secret=""
                disabled={disabled}
                onClick={onGenerateSigningSecret}
                style={{
                  ...SECONDARY_BUTTON,
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  ...disabledStyle(disabled),
                }}
              >
                <RotateIcon size={13} />
                <span>{copy.webhook.generateSecretButton}</span>
              </button>
              <button
                type="button"
                data-routine-btn="secondary"
                data-webhook-copy-draft-secret=""
                disabled={disabled || signingSecret.trim().length === 0}
                onClick={() => void handleCopyDraftSecret()}
                style={{
                  ...SECONDARY_BUTTON,
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  ...disabledStyle(disabled || signingSecret.trim().length === 0),
                }}
              >
                {copiedSecret && signingSecret.trim().length > 0 ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                <span>
                  {copiedSecret && signingSecret.trim().length > 0
                    ? copy.webhook.copiedButton
                    : copy.webhook.copySecretButton}
                </span>
              </button>
            </div>
            {signingSecretError ? (
              <div
                id={`${secretId}-err`}
                role="alert"
                style={text(12, "var(--signal-danger, var(--goat2-danger))")}
              >
                {signingSecretError}
              </div>
            ) : (
              <div id={`${secretId}-hint`} style={text(12, FAINT)}>
                {selectedPreset === "standard_webhooks"
                  ? copy.webhook.signingSecretSvixHint
                  : copy.webhook.signingSecretHint}
              </div>
            )}
          </div>
        </div>
      ) : null}
    </div>
  );
}
