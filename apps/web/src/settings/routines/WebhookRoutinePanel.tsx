import { CardPreview } from "../../CardPreview.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import type { WebLocale } from "../../i18n/index.ts";
import { INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { disabledStyle, MONO_TEXT, StatusPill, SUBTLE_BOX_STYLE } from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import type {
  RoutineEntry,
  RoutinesMutationResult,
  RoutineWebhookSchedule,
  WebhookDeliveriesListResult,
} from "./types.ts";
import { useWebhookDeliveries } from "./useWebhookDeliveries.ts";
import { useWebhookPanelActions } from "./useWebhookPanelActions.ts";
import { WebhookCaptureSection } from "./WebhookCaptureSection.tsx";
import { WEBHOOK_BUTTON, WebhookCredentials } from "./WebhookCredentials.tsx";
import { WebhookDeliveriesDrawer } from "./WebhookDeliveriesDrawer.tsx";
import { DeliveriesIcon, TestPlayIcon } from "./WebhookIcons.tsx";
import {
  getWebhookPreset,
  inferWebhookPreset,
  type WebhookDeliveryRecord,
  type WebhookSecretRotateResult,
  type WebhookTestEventResult,
} from "./webhookPresets.ts";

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
  const {
    open: drawerOpen,
    loading: deliveriesLoading,
    error: deliveriesError,
    deliveries,
    triggerRef: deliveriesTriggerRef,
    focusOnOpen,
    load: loadDeliveries,
    record: recordDelivery,
    reloadIfOpen,
    toggle: toggleDeliveries,
    close: closeDeliveries,
    replay,
    loadPayload,
  } = useWebhookDeliveries({
    routineId: routine.id,
    copy,
    onListDeliveries,
    onGetDelivery,
    onReplayDelivery,
  });
  const { attachPanel, ...actions } = useWebhookPanelActions(copy.webhook.copyFailedError);
  const testPending = actions.pending === "test";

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
  const filterCount = schedule.filters?.length ?? 0;

  const toggleCapture = (next: boolean) => {
    if (!onToggleCaptureMode || disabled) return;
    void actions.run("capture", {
      request: () => onToggleCaptureMode(routine.id, next),
      failureMessage: copy.webhook.captureModeError,
      keepNotice: true,
    });
  };

  const sendTestEvent = () => {
    if (!onSendTestEvent || disabled) return;
    void actions.run("test", {
      request: () => onSendTestEvent(routine.id),
      failureMessage: copy.webhook.testEventError,
      onSuccess: (result) => {
        const testDelivery = result?.delivery ?? null;
        const isOwnerDelivery =
          testDelivery !== null &&
          ((testDelivery.source !== undefined && testDelivery.source !== "external") ||
            testDelivery.signatureVerified === false);
        actions.setNotice(
          result?.message ||
            (isOwnerDelivery ? copy.webhook.testEventOwnerSuccess : copy.webhook.testEventSuccess),
        );
        if (testDelivery) {
          recordDelivery(testDelivery);
        } else {
          reloadIfOpen();
        }
      },
    });
  };

  return (
    <div
      ref={attachPanel}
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
        <span data-webhook-preset-badge={presetId} style={text(12, INK, 600)}>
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

      <WebhookCredentials
        routineId={routine.id}
        schedule={schedule}
        presetId={presetId}
        copy={copy}
        disabled={disabled}
        actions={actions}
        onRotateSecret={onRotateSecret}
        onReplaceSigningSecret={onReplaceSigningSecret}
      />

      <WebhookCaptureSection
        routineId={routine.id}
        routineTitle={routine.title}
        schedule={schedule}
        locale={locale}
        copy={copy}
        disabled={disabled || actions.pending === "capture" || !onToggleCaptureMode}
        onToggle={toggleCapture}
      />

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
            onClick={() => sendTestEvent()}
            style={{ ...WEBHOOK_BUTTON, ...disabledStyle(disabled || testPending) }}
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
            onClick={toggleDeliveries}
            style={{ ...WEBHOOK_BUTTON, ...disabledStyle(disabled) }}
          >
            <DeliveriesIcon size={14} />
            <span>{copy.webhook.deliveriesButton}</span>
          </button>
        ) : null}
      </div>

      {actions.notice ? (
        <div role="status" aria-live="polite" style={text(12, MUTED)}>
          {actions.notice}
        </div>
      ) : null}

      {actions.error ? (
        <div
          role="alert"
          style={text(12, "var(--signal-danger, var(--goat2-danger))")}
        >
          <HostErrorText message={actions.error} />
        </div>
      ) : null}

      <WebhookDeliveriesDrawer
        drawerRef={focusOnOpen}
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
        onReplay={replay}
        {...(onGetDelivery ? { onLoadPayload: loadPayload } : {})}
        {...(onOpenThread
          ? { onOpenThread, openThreadLabel: copy.openLastRunThreadButton }
          : {})}
      />
    </div>
  );
}
