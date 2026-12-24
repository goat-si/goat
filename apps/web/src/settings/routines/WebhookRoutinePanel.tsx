import { useRef, useState, type CSSProperties } from "react";
import { CardPreview } from "../../CardPreview.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import type { WebLocale } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import {
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  SECONDARY_BUTTON,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import {
  formatRoutineTimestamp,
  type RoutineEntry,
  type RoutinesMutationResult,
  type RoutineWebhookSchedule,
  type WebhookDeliveriesListResult,
} from "./types.ts";
import { WebhookDeliveriesDrawer } from "./WebhookDeliveriesDrawer.tsx";
import {
  CaptureIcon,
  CheckIcon,
  CopyIcon,
  CrossIcon,
  DeliveriesIcon,
  RotateIcon,
  TestPlayIcon,
} from "./WebhookIcons.tsx";
import {
  generateWebhookSigningSecret,
  isSignedWebhookPreset,
  isValidStandardWebhooksSecret,
} from "./webhookHostCodec.ts";
import {
  formatBearerAuthHeader,
  formatJsonPreview,
  getWebhookPreset,
  inferWebhookPreset,
  maskWebhookSecret,
  maskWebhookUrl,
  type WebhookDeliveryRecord,
  type WebhookSecretRotateResult,
  type WebhookTestEventResult,
} from "./webhookPresets.ts";
import { shownWebhookUrl, usePublicWebhookBase } from "./publicWebhookBase.ts";

export interface WebhookRoutinePanelProps {
  readonly routine: RoutineEntry;
  readonly schedule: RoutineWebhookSchedule;
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  readonly disabled?: boolean;
  readonly onRotateSecret?: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookSecretRotateResult>>;
  readonly onReplaceSigningSecret?: (
    id: string,
    secret: string,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onToggleCaptureMode?: (
    id: string,
    captureMode: boolean,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onSendTestEvent?: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookTestEventResult>>;
  readonly onListDeliveries?: (
    id: string,
    limit?: number,
  ) => Promise<WebhookDeliveriesListResult>;
  readonly onGetDelivery?: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  readonly onReplayDelivery?: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  readonly onOpenThread?: (threadId: string) => void;
}

type CopyTarget = "url" | "secret" | "bearer" | "draft-secret";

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
  borderRadius: 6,
  padding: "4px 8px",
  minWidth: 0,
  flex: "1 1 220px",
};

const ACTION_BTN_CONTENT: CSSProperties = {
  ...SECONDARY_BUTTON,
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
};

async function copyTextToClipboard(value: string): Promise<boolean> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

export function WebhookRoutinePanel({
  routine,
  schedule,
  locale,
  copy,
  disabled = false,
  onRotateSecret,
  onReplaceSigningSecret,
  onToggleCaptureMode,
  onSendTestEvent,
  onListDeliveries,
  onGetDelivery,
  onReplayDelivery,
  onOpenThread,
}: WebhookRoutinePanelProps) {
  const [copiedTarget, setCopiedTarget] = useState<CopyTarget | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const [confirmingRotate, setConfirmingRotate] = useState(false);
  const [rotatePending, setRotatePending] = useState(false);
  const [replacingSecret, setReplacingSecret] = useState(false);
  const [replacementSecret, setReplacementSecret] = useState("");
  const [replacementError, setReplacementError] = useState<string | null>(null);
  const [replacePending, setReplacePending] = useState(false);
  const [capturePending, setCapturePending] = useState(false);
  const [testPending, setTestPending] = useState(false);
  const [panelNotice, setPanelNotice] = useState<string | null>(null);
  const [panelError, setPanelError] = useState<string | null>(null);

  const [drawerOpen, setDrawerOpen] = useState(false);
  const [deliveriesLoading, setDeliveriesLoading] = useState(false);
  const [deliveriesError, setDeliveriesError] = useState<string | null>(null);
  const [deliveries, setDeliveries] = useState<readonly WebhookDeliveryRecord[]>([]);

  const actionLockRef = useRef(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);
  const deliveriesSeqRef = useRef(0);
  const justOpenedDrawerRef = useRef(false);
  const deliveriesTriggerRef = useRef<HTMLButtonElement | null>(null);

  const presetId = inferWebhookPreset({
    preset: schedule.preset ?? null,
    scheme: schedule.scheme ?? null,
    signatureSet: Boolean(schedule.signatureSet),
    signatureHeader: schedule.signatureHeader ?? null,
    signaturePrefix: schedule.signaturePrefix ?? null,
    signatureEncoding: schedule.signatureEncoding ?? null,
    timestampHeader: schedule.timestampHeader ?? null,
  });
  const presetConfig = getWebhookPreset(presetId);
  const presetLabel = copy.webhook.presets[presetId].label;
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
  const captureModeOn = schedule.captureMode === true;
  const filterCount = schedule.filters?.length ?? 0;

  const markCopied = (target: CopyTarget) => {
    setCopyError(null);
    setCopiedTarget(target);
    if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    copyTimerRef.current = setTimeout(() => {
      copyTimerRef.current = null;
      setCopiedTarget((current) => (current === target ? null : current));
    }, 1800);
  };

  const handleCopy = async (target: CopyTarget, value: string | null) => {
    if (!value) return;
    const ok = await copyTextToClipboard(value);
    if (!mountedRef.current) return;
    if (ok) {
      markCopied(target);
    } else {
      setCopyError(copy.webhook.copyFailedError);
    }
  };

  const loadDeliveries = async () => {
    if (!onListDeliveries) {
      setDeliveriesError(copy.webhook.deliveriesError);
      return;
    }
    const seq = ++deliveriesSeqRef.current;
    setDeliveriesLoading(true);
    setDeliveriesError(null);
    await (async () => {
      try {
        const result = await onListDeliveries(routine.id, 20);
        if (seq !== deliveriesSeqRef.current) return;
        if (result.ok) {
          setDeliveries(result.deliveries);
        } else {
          setDeliveriesError(result.message || copy.webhook.deliveriesError);
        }
      } catch {
        if (seq !== deliveriesSeqRef.current) return;
        setDeliveriesError(copy.webhook.deliveriesError);
      }
    })().finally(() => {
      if (seq === deliveriesSeqRef.current) {
        setDeliveriesLoading(false);
      }
    });
  };

  const handleRotateConfirm = async () => {
    if (!onRotateSecret || isSignedMode || disabled || rotatePending || actionLockRef.current) return;
    actionLockRef.current = true;
    setRotatePending(true);
    setPanelError(null);
    setPanelNotice(null);
    await (async () => {
      try {
        const result = await onRotateSecret(routine.id);
        if (result.ok) {
          setConfirmingRotate(false);
          setPanelNotice(copy.webhook.rotateTokenSuccessNotice);
        } else {
          setPanelError(result.message || copy.webhook.rotateTokenError);
        }
      } catch {
        setPanelError(copy.webhook.rotateTokenError);
      }
    })().finally(() => {
      actionLockRef.current = false;
      setRotatePending(false);
    });
  };

  const handleReplaceSecretSubmit = async () => {
    if (!onReplaceSigningSecret || !isSignedMode || disabled || replacePending || actionLockRef.current) {
      return;
    }
    const trimmed = replacementSecret.trim();
    if (trimmed.length === 0) {
      setReplacementError(copy.webhook.signingSecretRequiredError);
      return;
    }
    if (presetId === "standard_webhooks" && !isValidStandardWebhooksSecret(trimmed)) {
      setReplacementError(copy.webhook.signingSecretBase64Error);
      return;
    }
    actionLockRef.current = true;
    setReplacePending(true);
    setReplacementError(null);
    setPanelError(null);
    setPanelNotice(null);
    await (async () => {
      try {
        const result = await onReplaceSigningSecret(routine.id, trimmed);
        if (result.ok) {
          setReplacementSecret("");
          setReplacingSecret(false);
          setPanelNotice(copy.webhook.replaceSecretSuccessNotice);
        } else {
          setPanelError(result.message || copy.webhook.replaceSecretError);
        }
      } catch {
        setPanelError(copy.webhook.replaceSecretError);
      }
    })().finally(() => {
      actionLockRef.current = false;
      setReplacePending(false);
    });
  };

  const handleLoadDeliveryPayload = async (
    deliveryId: string,
  ): Promise<{ readonly ok: boolean; readonly hasPayload?: boolean; readonly message?: string }> => {
    if (!onGetDelivery) {
      return { ok: false, message: copy.webhook.deliveryLoadPayloadError };
    }
    const result = await onGetDelivery(routine.id, deliveryId);
    if (!result.ok || !result.routine) {
      return { ok: false, message: result.ok ? copy.webhook.deliveryLoadPayloadError : result.message };
    }
    const detailed = result.routine;
    setDeliveries((prev) =>
      prev.map((item) => (item.deliveryId === detailed.deliveryId ? detailed : item)),
    );
    return { ok: true, hasPayload: detailed.payloadPreview !== null };
  };

  const handleCaptureToggle = async (next: boolean) => {
    if (!onToggleCaptureMode || disabled || capturePending || actionLockRef.current) return;
    actionLockRef.current = true;
    setCapturePending(true);
    setPanelError(null);
    await (async () => {
      try {
        const result = await onToggleCaptureMode(routine.id, next);
        if (!result.ok) {
          setPanelError(result.message || copy.webhook.captureModeError);
        }
      } catch {
        setPanelError(copy.webhook.captureModeError);
      }
    })().finally(() => {
      actionLockRef.current = false;
      setCapturePending(false);
    });
  };

  const handleTestEvent = async () => {
    if (!onSendTestEvent || disabled || testPending || actionLockRef.current) return;
    actionLockRef.current = true;
    setTestPending(true);
    setPanelError(null);
    setPanelNotice(null);
    await (async () => {
      try {
        const result = await onSendTestEvent(routine.id);
        if (result.ok) {
          const testDelivery = result.routine?.delivery ?? null;
          const isOwnerDelivery =
            testDelivery !== null &&
            ((testDelivery.source !== undefined && testDelivery.source !== "external") ||
              testDelivery.signatureVerified === false);
          setPanelNotice(
            result.routine?.message ||
              (isOwnerDelivery
                ? copy.webhook.testEventOwnerSuccess
                : copy.webhook.testEventSuccess),
          );
          if (testDelivery) {
            deliveriesSeqRef.current += 1;
            setDeliveriesLoading(false);
            setDeliveries((prev) => [
              testDelivery,
              ...prev.filter((item) => item.deliveryId !== testDelivery.deliveryId),
            ]);
          } else if (drawerOpen && onListDeliveries) {
            void loadDeliveries();
          }
        } else {
          setPanelError(result.message || copy.webhook.testEventError);
        }
      } catch {
        setPanelError(copy.webhook.testEventError);
      }
    })().finally(() => {
      actionLockRef.current = false;
      setTestPending(false);
    });
  };

  const handleOpenDeliveries = () => {
    if (drawerOpen) {
      setDrawerOpen(false);
      return;
    }
    justOpenedDrawerRef.current = true;
    setDrawerOpen(true);
    void loadDeliveries();
  };

  const handleReplay = async (
    deliveryId: string,
  ): Promise<{ readonly ok: boolean; readonly message?: string }> => {
    if (!onReplayDelivery) {
      return { ok: false, message: copy.webhook.deliveryReplayError };
    }
    const result = await onReplayDelivery(routine.id, deliveryId);
    if (result.ok) {
      const replayed = result.routine;
      if (replayed) {
        deliveriesSeqRef.current += 1;
        setDeliveriesLoading(false);
        setDeliveries((prev) => [
          replayed,
          ...prev.filter((item) => item.deliveryId !== replayed.deliveryId),
        ]);
        if (!replayed.ok || replayed.status === "failed" || replayed.status === "filtered") {
          return { ok: false, message: replayed.reason || copy.webhook.deliveryReplayError };
        }
      }
      return { ok: true, message: copy.webhook.deliveryReplaySuccess };
    }
    return { ok: false, message: result.message || copy.webhook.deliveryReplayError };
  };

  const capturedSample = schedule.capturedSample ?? null;
  const formattedSample = capturedSample ? formatJsonPreview(capturedSample.payload) : "";

  const closeDeliveries = () => {
    setDrawerOpen(false);
    deliveriesTriggerRef.current?.focus();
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
      data-webhook-panel={routine.id}
      onKeyDown={(event) => {
        if (drawerOpen && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          closeDeliveries();
        }
      }}
      style={{ ...SUBTLE_BOX_STYLE, gap: 10 }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <span
          data-webhook-preset-badge={presetId}
          style={{
            display: "inline-flex",
            alignItems: "center",
            padding: "2px 8px",
            borderRadius: 6,
            backgroundColor: "var(--surface-well)",
            border: "var(--hairline-width, 1px) solid var(--border-subtle)",
            ...text(12, INK, 600),
          }}
        >
          {presetLabel}
        </span>
        <StatusPill
          label={schedule.signatureSet ? copy.webhookSignatureSet : copy.webhookSignatureNone}
          tone={schedule.signatureSet ? "ready" : "muted"}
          dot
        />
        {schedule.signatureHeader ?? presetConfig.defaultHeader ? (
          <span style={{ ...text(12, MUTED), ...MONO_TEXT }}>
            <CardPreview text={schedule.signatureHeader ?? presetConfig.defaultHeader ?? ""} />
          </span>
        ) : null}
        {filterCount > 0 ? (
          <span style={text(12, MUTED, 500)}>
            {filterCount === 1
              ? copy.webhook.activeFilterSingle
              : copy.webhook.activeFiltersCount(filterCount)}
          </span>
        ) : null}
      </div>

      {/* Webhook URL row */}
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span style={text(12, FAINT, 500)}>{copy.webhook.urlLabel}</span>
        {webhookUrl ? (
          <div style={CREDENTIAL_ROW}>
            <div data-webhook-url={routine.id} style={CODE_CHIP_STYLE}>
              <CardPreview text={maskedUrl ?? ""} />
            </div>
            <button
              type="button"
              data-routine-btn="secondary"
              data-webhook-copy="url"
              onClick={() => void handleCopy("url", webhookUrl)}
              style={ACTION_BTN_CONTENT}
            >
              {copiedTarget === "url" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
              <span>{copiedTarget === "url" ? copy.webhook.copiedButton : copy.webhook.copyUrlButton}</span>
            </button>
          </div>
        ) : schedule.webhookUrlUnavailableReason ? (
          <div style={{ ...text(12, MUTED), maxWidth: "65ch" }}>
            <CardPreview text={schedule.webhookUrlUnavailableReason} />
          </div>
        ) : null}
      </div>

      {isSignedMode ? (
        /* Signed HMAC modes: write-only Signing Secret replacement (never rotate_webhook_token) */
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={text(12, FAINT, 500)}>{copy.webhook.secretLabel}</span>
          <div style={CREDENTIAL_ROW}>
            <div data-webhook-secret-preview={routine.id} style={CODE_CHIP_STYLE}>
              {maskedSecret ?? copy.webhook.secretWriteOnlyStored}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              {rawSecret ? (
                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-webhook-copy="secret"
                  onClick={() => void handleCopy("secret", rawSecret)}
                  style={ACTION_BTN_CONTENT}
                >
                  {copiedTarget === "secret" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                  <span>
                    {copiedTarget === "secret" ? copy.webhook.copiedButton : copy.webhook.copySecretButton}
                  </span>
                </button>
              ) : null}
              {onReplaceSigningSecret ? (
                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-webhook-replace-secret=""
                  disabled={disabled || replacePending}
                  onClick={() => {
                    setPanelError(null);
                    setReplacementError(null);
                    setReplacingSecret((open) => {
                      if (open) setReplacementSecret("");
                      return !open;
                    });
                  }}
                  style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(disabled || replacePending) }}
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
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 8,
                padding: "8px 10px",
                borderRadius: 8,
                backgroundColor: "var(--surface-well)",
                border: "var(--hairline-width, 1px) solid var(--border-subtle)",
              }}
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
                  style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(replacePending) }}
                >
                  <RotateIcon size={13} />
                  <span>{copy.webhook.generateSecretButton}</span>
                </button>
                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-webhook-replace-secret-copy=""
                  disabled={replacePending || replacementSecret.trim().length === 0}
                  onClick={() => void handleCopy("draft-secret", replacementSecret.trim() || null)}
                  style={{
                    ...ACTION_BTN_CONTENT,
                    ...disabledStyle(replacePending || replacementSecret.trim().length === 0),
                  }}
                >
                  {copiedTarget === "draft-secret" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                  <span>
                    {copiedTarget === "draft-secret"
                      ? copy.webhook.copiedButton
                      : copy.webhook.copySecretButton}
                  </span>
                </button>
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
                  onClick={() => void handleReplaceSecretSubmit()}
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
      ) : (
        /* Token / Bearer modes (url_token): Copy Bearer header + Rotate token (rotate_webhook_token) */
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={text(12, FAINT, 500)}>{copy.webhook.bearerHeaderLabel}</span>
          <div style={CREDENTIAL_ROW}>
            <div data-webhook-bearer-preview={routine.id} style={CODE_CHIP_STYLE}>
              {maskedBearerHeader}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <button
                type="button"
                data-routine-btn="secondary"
                data-webhook-copy="bearer"
                disabled={!copyableBearerHeader}
                onClick={() => void handleCopy("bearer", copyableBearerHeader)}
                style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(!copyableBearerHeader) }}
              >
                {copiedTarget === "bearer" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                <span>
                  {copiedTarget === "bearer" ? copy.webhook.copiedButton : copy.webhook.copyBearerButton}
                </span>
              </button>
              {onRotateSecret ? (
                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-webhook-rotate-token=""
                  disabled={disabled || rotatePending}
                  onClick={() => {
                    setPanelError(null);
                    setConfirmingRotate((open) => !open);
                  }}
                  style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(disabled || rotatePending) }}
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
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 8,
                padding: "8px 10px",
                borderRadius: 8,
                backgroundColor: "var(--surface-well)",
                border: "var(--hairline-width, 1px) solid var(--border-subtle)",
              }}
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
                  onClick={() => void handleRotateConfirm()}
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
      )}

      {/* Capture Mode (0-LLM) toggle + Verified sample payload preview */}
      <div
        data-webhook-capture-section={routine.id}
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 8,
          paddingTop: 8,
          borderTop: `var(--hairline-width, 1px) solid ${LINE}`,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
          <div style={{ display: "flex", alignItems: "flex-start", gap: 8, minWidth: 0, flex: "1 1 240px" }}>
            <span style={{ color: INK, marginTop: 2 }}>
              <CaptureIcon size={15} />
            </span>
            <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
              <span style={text(12, INK, 600)}>{copy.webhook.captureModeLabel}</span>
              <span style={{ ...text(12, MUTED), maxWidth: "68ch" }}>{copy.webhook.captureModeHint}</span>
            </div>
          </div>
          <Toggle
            on={captureModeOn}
            disabled={disabled || capturePending || !onToggleCaptureMode}
            label={copy.webhook.captureModeToggleLabel(routine.title)}
            onChange={(next) => void handleCaptureToggle(next)}
          />
        </div>

        {captureModeOn || capturedSample ? (
          <div
            data-webhook-captured-sample={routine.id}
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 6,
              padding: "10px 12px",
              borderRadius: 8,
              backgroundColor: "var(--surface-well)",
              border: "var(--hairline-width, 1px) solid var(--border-subtle)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span style={text(12, INK, 600)}>
                {capturedSample &&
                !capturedSample.verified &&
                capturedSample.source &&
                capturedSample.source !== "external"
                  ? copy.webhook.captureSampleOwnerTitle
                  : copy.webhook.captureSampleTitle}
              </span>
              {capturedSample ? (
                <>
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 4,
                      ...text(
                        12,
                        capturedSample.verified
                          ? "var(--signal-success, var(--goat2-status-ready))"
                          : capturedSample.source && capturedSample.source !== "external"
                            ? MUTED
                            : "var(--signal-danger, var(--goat2-danger))",
                        600,
                      ),
                    }}
                  >
                    {capturedSample.verified ||
                    (capturedSample.source && capturedSample.source !== "external") ? (
                      <CheckIcon size={13} />
                    ) : (
                      <CrossIcon size={13} />
                    )}
                    <span>
                      {capturedSample.verified
                        ? copy.webhook.captureSampleVerified
                        : capturedSample.source === "owner_replay"
                          ? copy.webhook.deliveryStatusOwnerReplay
                          : capturedSample.source === "owner_test"
                            ? copy.webhook.deliveryStatusOwnerTest
                            : copy.webhook.captureSampleUnverified}
                    </span>
                  </span>
                  {capturedSample.eventType ? (
                    <span
                      style={{
                        ...MONO_TEXT,
                        ...text(12, MUTED, 500),
                        backgroundColor: "var(--surface-code-well)",
                        borderRadius: 4,
                        padding: "1px 6px",
                      }}
                    >
                      {capturedSample.eventType}
                    </span>
                  ) : null}
                  <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums", marginLeft: "auto" }}>
                    {formatRoutineTimestamp(capturedSample.receivedAt, locale)}
                  </span>
                </>
              ) : null}
            </div>
            {capturedSample ? (
              <pre
                style={{
                  ...MONO_TEXT,
                  ...text(12, INK),
                  margin: 0,
                  padding: "8px 10px",
                  borderRadius: 6,
                  backgroundColor: "var(--surface-code-well)",
                  maxHeight: 180,
                  overflow: "auto",
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                }}
              >
                {formattedSample}
              </pre>
            ) : (
              <span style={text(12, MUTED)}>{copy.webhook.captureSampleWaiting}</span>
            )}
          </div>
        ) : null}
      </div>

      {/* Test Event & Recent Deliveries toolbar */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: 8,
          flexWrap: "wrap",
          paddingTop: 8,
          borderTop: `var(--hairline-width, 1px) solid ${LINE}`,
        }}
      >
        {onSendTestEvent ? (
          <button
            type="button"
            data-routine-btn="secondary"
            data-webhook-test-event=""
            disabled={disabled || testPending}
            onClick={() => void handleTestEvent()}
            style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(disabled || testPending) }}
          >
            <TestPlayIcon size={14} />
            <span>{testPending ? copy.webhook.testingEventButton : copy.webhook.testEventButton}</span>
          </button>
        ) : null}
        {onListDeliveries ? (
          <button
            ref={deliveriesTriggerRef}
            type="button"
            data-routine-btn="secondary"
            data-webhook-deliveries-toggle=""
            aria-expanded={drawerOpen}
            disabled={disabled}
            onClick={handleOpenDeliveries}
            style={{ ...ACTION_BTN_CONTENT, ...disabledStyle(disabled) }}
          >
            <DeliveriesIcon size={14} />
            <span>{copy.webhook.deliveriesButton}</span>
          </button>
        ) : null}
      </div>

      {panelNotice ? (
        <div role="status" aria-live="polite" style={text(12, MUTED)}>
          {panelNotice}
        </div>
      ) : null}

      {copyError || panelError ? (
        <div
          role="alert"
          style={text(12, "var(--signal-danger, var(--goat2-danger))")}
        >
          <HostErrorText message={copyError ?? panelError ?? ""} />
        </div>
      ) : null}

      <WebhookDeliveriesDrawer
        drawerRef={(node) => {
          if (node && justOpenedDrawerRef.current) {
            justOpenedDrawerRef.current = false;
            node.focus();
          }
        }}
        open={drawerOpen}
        routineTitle={routine.title}
        locale={locale}
        labels={{
          title: copy.webhook.deliveriesTitle,
          closeLabel: copy.closeFormButton,
          refreshLabel: copy.webhook.deliveriesRefresh,
          loadingLabel: copy.webhook.deliveriesLoading,
          emptyTitle: copy.webhook.deliveriesEmptyTitle,
          emptyBody: copy.webhook.deliveriesEmptyBody,
          errorFallback: copy.webhook.deliveriesError,
          retryLabel: copy.retryButton,
          statusVerified: copy.webhook.deliveryStatusVerified,
          statusOwnerTest: copy.webhook.deliveryStatusOwnerTest,
          statusOwnerReplay: copy.webhook.deliveryStatusOwnerReplay,
          statusFailed: copy.webhook.deliveryStatusFailed,
          statusCaptured: copy.webhook.deliveryStatusCaptured,
          statusFiltered: copy.webhook.deliveryStatusFiltered,
          payloadLabel: copy.webhook.deliveryPayloadLabel,
          showPayloadLabel: copy.webhook.deliveryShowPayload,
          hidePayloadLabel: copy.webhook.deliveryHidePayload,
          replayLabel: copy.webhook.deliveryReplayButton,
          replayingLabel: copy.webhook.deliveryReplayingButton,
          replaySuccessNotice: copy.webhook.deliveryReplaySuccess,
          replayErrorFallback: copy.webhook.deliveryReplayError,
          replayedBadge: copy.webhook.deliveryReplayedBadge,
          noPayloadLabel: copy.webhook.deliveryNoPayload,
          loadingPayloadLabel: copy.webhook.deliveryLoadingPayload,
          loadPayloadErrorFallback: copy.webhook.deliveryLoadPayloadError,
        }}
        loading={deliveriesLoading}
        error={deliveriesError}
        deliveries={deliveries}
        onClose={closeDeliveries}
        onRefresh={() => void loadDeliveries()}
        onReplay={handleReplay}
        {...(onGetDelivery ? { onLoadPayload: handleLoadDeliveryPayload } : {})}
        {...(onOpenThread
          ? { onOpenThread, openThreadLabel: copy.openLastRunThreadButton }
          : {})}
      />
    </div>
  );
}
