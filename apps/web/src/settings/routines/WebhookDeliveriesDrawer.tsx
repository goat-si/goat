import { useId, useRef, useState, type CSSProperties, type RefCallback } from "react";
import type { WebLocale } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { MONO_TEXT, SECONDARY_BUTTON, disabledStyle } from "../projects/styles.tsx";
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CrossIcon,
  DeliveriesIcon,
  ReplayIcon,
  RotateIcon,
} from "./WebhookIcons.tsx";
import { uiDateTimeFormat } from "../../uiDateTime.ts";

export interface WebhookDeliveriesDrawerLabels {
  readonly title: string;
  readonly closeLabel: string;
  readonly refreshLabel: string;
  readonly loadingLabel: string;
  readonly emptyTitle: string;
  readonly emptyBody: string;
  readonly errorFallback: string;
  readonly retryLabel: string;
  readonly statusVerified: string;
  readonly statusOwnerTest?: string;
  readonly statusOwnerReplay?: string;
  readonly statusFailed: string;
  readonly statusCaptured: string;
  readonly statusFiltered: string;
  readonly payloadLabel: string;
  readonly showPayloadLabel: string;
  readonly hidePayloadLabel: string;
  readonly replayLabel: string;
  readonly replayingLabel: string;
  readonly replaySuccessNotice: string;
  readonly replayErrorFallback: string;
  readonly replayedBadge: string;
  readonly noPayloadLabel: string;
  readonly loadingPayloadLabel?: string;
  readonly loadPayloadErrorFallback?: string;
}

export interface WebhookDeliveryDrawerItem {
  readonly deliveryId: string;
  readonly receivedAt: string;
  readonly status: "verified" | "owner" | "failed" | "captured" | "filtered";
  readonly ok: boolean;
  readonly source?: "external" | "owner_test" | "owner_replay";
  readonly signatureVerified?: boolean;
  readonly reason: string | null;
  readonly payloadPreview: string | null;
  readonly bodyBytes?: number | null;
  readonly eventType?: string | null;
  readonly replayedFromDeliveryId?: string | null;
  readonly runThreadId?: string | null;
}

export interface WebhookDeliveriesDrawerProps {
  readonly open: boolean;
  readonly routineTitle: string;
  readonly locale: WebLocale;
  readonly labels: WebhookDeliveriesDrawerLabels;
  readonly loading: boolean;
  readonly error: string | null;
  readonly deliveries: readonly WebhookDeliveryDrawerItem[];
  readonly onClose: () => void;
  readonly onRefresh: () => void;
  readonly onReplay: (deliveryId: string) => Promise<{ readonly ok: boolean; readonly message?: string }>;
  readonly onLoadPayload?: (
    deliveryId: string,
  ) => Promise<{ readonly ok: boolean; readonly hasPayload?: boolean; readonly message?: string }>;
  readonly onOpenThread?: (threadId: string) => void;
  readonly openThreadLabel?: string;
  readonly drawerRef?: RefCallback<HTMLElement>;
}

interface ReplayFeedback {
  readonly kind: "success" | "error";
  readonly message: string;
}

const PANEL_STYLE: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  marginTop: 12,
  overflow: "hidden",
  display: "flex",
  flexDirection: "column",
  minHeight: 0,
  border: "var(--hairline-width, 1px) solid var(--border-subtle)",
  borderRadius: "var(--radius-row)",
  backgroundColor: "var(--surface-popover)",
  color: INK,
};

const ICON_BUTTON_STYLE: CSSProperties = {
  all: "unset",
  boxSizing: "border-box",
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  width: 28,
  height: 28,
  flexShrink: 0,
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  color: MUTED,
  cursor: "pointer",
};

const FACT_STYLE: CSSProperties = {
  ...text(12, MUTED),
  whiteSpace: "nowrap",
};

const LOADING_ROWS = [0, 1, 2] as const;

function formatDeliveryTimestamp(receivedAt: string, locale: WebLocale): string {
  const parsed = new Date(receivedAt);
  if (Number.isNaN(parsed.getTime())) return receivedAt;
  try {
    return uiDateTimeFormat({ dateStyle: "medium", timeStyle: "medium" }, locale).format(parsed);
  } catch {
    return receivedAt;
  }
}

export function WebhookDeliveriesDrawer({
  open,
  routineTitle,
  locale,
  labels,
  loading,
  error,
  deliveries,
  onClose,
  onRefresh,
  onReplay,
  onLoadPayload,
  onOpenThread,
  openThreadLabel,
  drawerRef,
}: WebhookDeliveriesDrawerProps) {
  const titleId = useId();
  const [expandedPayloadIds, setExpandedPayloadIds] = useState<readonly string[]>([]);
  const [loadingPayloadIds, setLoadingPayloadIds] = useState<readonly string[]>([]);
  const [emptyPayloadIds, setEmptyPayloadIds] = useState<readonly string[]>([]);
  const [payloadErrors, setPayloadErrors] = useState<Readonly<Record<string, string>>>({});
  const pendingPayloadRef = useRef<Set<string>>(new Set());
  const [pendingReplayIds, setPendingReplayIds] = useState<readonly string[]>([]);
  const pendingReplayRef = useRef<Set<string>>(new Set());
  const [replayFeedback, setReplayFeedback] = useState<Readonly<Record<string, ReplayFeedback>>>({});

  if (!open) return null;

  const statusLabelFor = (delivery: WebhookDeliveryDrawerItem): string => {
    if (delivery.status === "owner") {
      return delivery.source === "owner_replay"
        ? (labels.statusOwnerReplay ?? labels.replayedBadge)
        : (labels.statusOwnerTest ?? labels.title);
    }
    if (delivery.status === "verified") return labels.statusVerified;
    if (delivery.status === "captured") return labels.statusCaptured;
    if (delivery.status === "filtered") return labels.statusFiltered;
    return labels.statusFailed;
  };

  const loadDeliveryPayload = async (deliveryId: string) => {
    if (!onLoadPayload || pendingPayloadRef.current.has(deliveryId)) return;
    pendingPayloadRef.current.add(deliveryId);
    setLoadingPayloadIds((current) =>
      current.includes(deliveryId) ? current : [...current, deliveryId],
    );
    setPayloadErrors((current) => {
      if (!(deliveryId in current)) return current;
      const next = { ...current };
      delete next[deliveryId];
      return next;
    });
    await (async () => {
      try {
        const result = await onLoadPayload(deliveryId);
        if (!result.ok) {
          setPayloadErrors((current) => ({
            ...current,
            [deliveryId]: result.message || labels.loadPayloadErrorFallback || labels.errorFallback,
          }));
        } else if (result.hasPayload === false) {
          setEmptyPayloadIds((current) =>
            current.includes(deliveryId) ? current : [...current, deliveryId],
          );
        }
      } catch {
        setPayloadErrors((current) => ({
          ...current,
          [deliveryId]: labels.loadPayloadErrorFallback || labels.errorFallback,
        }));
      }
    })().finally(() => {
      pendingPayloadRef.current.delete(deliveryId);
      setLoadingPayloadIds((current) => current.filter((id) => id !== deliveryId));
    });
  };

  const togglePayload = (delivery: WebhookDeliveryDrawerItem) => {
    const isExpanded = expandedPayloadIds.includes(delivery.deliveryId);
    setExpandedPayloadIds((current) =>
      isExpanded
        ? current.filter((id) => id !== delivery.deliveryId)
        : [...current, delivery.deliveryId],
    );
    if (!isExpanded && delivery.payloadPreview === null && onLoadPayload) {
      void loadDeliveryPayload(delivery.deliveryId);
    }
  };

  const replayDelivery = async (deliveryId: string) => {
    if (pendingReplayRef.current.has(deliveryId) || pendingReplayIds.includes(deliveryId)) return;
    pendingReplayRef.current.add(deliveryId);
    setPendingReplayIds((current) => [...current, deliveryId]);
    setReplayFeedback((current) => {
      const next = { ...current };
      delete next[deliveryId];
      return next;
    });
    await (async () => {
      try {
        const result = await onReplay(deliveryId);
        setReplayFeedback((current) => ({
          ...current,
          [deliveryId]: result.ok
            ? { kind: "success", message: result.message || labels.replaySuccessNotice }
            : { kind: "error", message: result.message || labels.replayErrorFallback },
        }));
      } catch {
        setReplayFeedback((current) => ({
          ...current,
          [deliveryId]: { kind: "error", message: labels.replayErrorFallback },
        }));
      }
    })().finally(() => {
      pendingReplayRef.current.delete(deliveryId);
      setPendingReplayIds((current) => current.filter((id) => id !== deliveryId));
    });
  };

  return (
    <section
      ref={drawerRef}
      tabIndex={-1}
      role="region"
      aria-labelledby={titleId}
      data-webhook-deliveries-drawer=""
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
      style={PANEL_STYLE}
    >
      <header
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          padding: "14px 16px 12px",
          borderBottom: `var(--hairline-width, 1px) solid ${LINE}`,
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", alignItems: "flex-start", gap: 8, minWidth: 0 }}>
          <span style={{ color: INK, marginTop: 2 }}>
            <DeliveriesIcon size={16} />
          </span>
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h3 id={titleId} style={{ ...text(14, INK, 600), margin: 0 }}>
              {labels.title}
            </h3>
            <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{routineTitle}</div>
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          <button
            type="button"
            aria-label={labels.refreshLabel}
            disabled={loading}
            onClick={onRefresh}
            style={{ ...SECONDARY_BUTTON, display: "inline-flex", alignItems: "center", gap: 6, ...disabledStyle(loading) }}
          >
            <RotateIcon size={14} />
            <span>{labels.refreshLabel}</span>
          </button>
          <button type="button" aria-label={labels.closeLabel} onClick={onClose} style={ICON_BUTTON_STYLE}>
            <CrossIcon size={16} />
          </button>
        </div>
      </header>

      <div
        style={{
          maxHeight: 480,
          overflowY: "auto",
          overscrollBehavior: "contain",
          padding: "0 16px",
        }}
      >
        {loading ? (
          <div
            role="status"
            aria-live="polite"
            aria-label={labels.loadingLabel}
            style={{ display: "flex", flexDirection: "column", gap: 10, padding: "16px 0" }}
          >
            {LOADING_ROWS.map((row) => (
              <div
                key={row}
                aria-hidden="true"
                style={{ height: 76, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "var(--surface-code-well)" }}
              />
            ))}
            <span style={text(12, MUTED)}>{labels.loadingLabel}</span>
          </div>
        ) : error !== null ? (
          <div
            role="alert"
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "flex-start",
              gap: 10,
              padding: "20px 0",
            }}
          >
            <div style={{ ...text(12, INK), overflowWrap: "anywhere" }}>{error || labels.errorFallback}</div>
            <button type="button" onClick={onRefresh} style={SECONDARY_BUTTON}>
              {labels.retryLabel}
            </button>
          </div>
        ) : deliveries.length === 0 ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 7,
              padding: "28px 12px",
              textAlign: "center",
            }}
          >
            <span aria-hidden="true" style={{ color: FAINT }}>
              <DeliveriesIcon size={22} />
            </span>
            <div style={text(13, INK, 600)}>{labels.emptyTitle}</div>
            <div style={{ ...text(12, MUTED), maxWidth: "48ch" }}>{labels.emptyBody}</div>
          </div>
        ) : (
          <ul style={{ listStyle: "none", margin: 0, padding: 0 }}>
            {deliveries.map((delivery, index) => {
              const payloadExpanded = expandedPayloadIds.includes(delivery.deliveryId);
              const replayPending = pendingReplayIds.includes(delivery.deliveryId);
              const feedback = replayFeedback[delivery.deliveryId];
              const payloadId = `${titleId}-payload-${index}`;
              const statusColor = delivery.ok
                ? "var(--signal-success, var(--goat2-status-ready))"
                : "var(--signal-danger, var(--goat2-danger))";
              return (
                <li
                  key={delivery.deliveryId}
                  data-webhook-delivery-id={delivery.deliveryId}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 9,
                    padding: "14px 0",
                    borderTop: index === 0 ? undefined : `var(--hairline-width, 1px) solid ${LINE}`,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", minWidth: 0 }}>
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 5, ...text(12, INK, 600) }}>
                      <span style={{ color: statusColor }}>
                        {delivery.ok ? <CheckIcon size={14} /> : <CrossIcon size={14} />}
                      </span>
                      <span>{statusLabelFor(delivery)}</span>
                    </span>
                    {delivery.status === "captured" &&
                    delivery.source &&
                    delivery.source !== "external" ? (
                      <span style={FACT_STYLE}>
                        {delivery.source === "owner_replay"
                          ? (labels.statusOwnerReplay ?? labels.replayedBadge)
                          : (labels.statusOwnerTest ?? labels.title)}
                      </span>
                    ) : null}
                    {delivery.eventType ? <span style={FACT_STYLE}>{delivery.eventType}</span> : null}
                    {delivery.replayedFromDeliveryId ? <span style={FACT_STYLE}>{labels.replayedBadge}</span> : null}
                    <time
                      dateTime={delivery.receivedAt}
                      style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums", marginLeft: "auto" }}
                    >
                      {formatDeliveryTimestamp(delivery.receivedAt, locale)}
                    </time>
                  </div>

                  {delivery.reason ? (
                    <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{delivery.reason}</div>
                  ) : null}

                  <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 6 }}>
                    {delivery.payloadPreview === null &&
                    (!onLoadPayload ||
                      delivery.bodyBytes === 0 ||
                      emptyPayloadIds.includes(delivery.deliveryId)) ? (
                      <span style={text(12, FAINT)}>{labels.noPayloadLabel}</span>
                    ) : (
                      <>
                        <button
                          type="button"
                          data-webhook-payload-toggle={delivery.deliveryId}
                          aria-expanded={payloadExpanded}
                          aria-controls={payloadId}
                          onClick={() => togglePayload(delivery)}
                          style={{
                            all: "unset",
                            boxSizing: "border-box",
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 5,
                            minHeight: 28,
                            borderRadius: "var(--radius-mark)",
                            cursor: "pointer",
                            ...text(12, INK, 500),
                          }}
                        >
                          {payloadExpanded ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
                          <span>{payloadExpanded ? labels.hidePayloadLabel : labels.showPayloadLabel}</span>
                        </button>
                        {payloadExpanded ? (
                          loadingPayloadIds.includes(delivery.deliveryId) ? (
                            <span role="status" aria-live="polite" style={text(12, MUTED)}>
                              {labels.loadingPayloadLabel ?? labels.loadingLabel}
                            </span>
                          ) : payloadErrors[delivery.deliveryId] ? (
                            <div
                              role="alert"
                              style={text(12, "var(--signal-danger, var(--goat2-danger))")}
                            >
                              {payloadErrors[delivery.deliveryId]}
                            </div>
                          ) : delivery.payloadPreview !== null ? (
                            <pre
                              id={payloadId}
                              aria-label={labels.payloadLabel}
                              style={{
                                ...MONO_TEXT,
                                ...text(12, INK),
                                boxSizing: "border-box",
                                width: "100%",
                                maxHeight: 220,
                                margin: 0,
                                padding: "10px 12px",
                                overflow: "auto",
                                whiteSpace: "pre-wrap",
                                wordBreak: "break-word",
                                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                                backgroundColor: "var(--surface-code-well)",
                                fontVariantNumeric: "tabular-nums",
                              }}
                            >
                              {delivery.payloadPreview}
                            </pre>
                          ) : (
                            <span style={text(12, FAINT)}>{labels.noPayloadLabel}</span>
                          )
                        ) : null}
                      </>
                    )}
                  </div>

                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <button
                      type="button"
                      disabled={replayPending}
                      aria-busy={replayPending}
                      onClick={() => {
                        void replayDelivery(delivery.deliveryId);
                      }}
                      style={{
                        ...SECONDARY_BUTTON,
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        ...disabledStyle(replayPending),
                      }}
                    >
                      <ReplayIcon size={14} />
                      <span>{replayPending ? labels.replayingLabel : labels.replayLabel}</span>
                    </button>
                    {delivery.runThreadId && onOpenThread && openThreadLabel ? (
                      <button
                        type="button"
                        onClick={() => {
                          if (delivery.runThreadId) onOpenThread(delivery.runThreadId);
                        }}
                        style={SECONDARY_BUTTON}
                      >
                        {openThreadLabel}
                      </button>
                    ) : null}
                  </div>

                  {feedback ? (
                    <div
                      role={feedback.kind === "error" ? "alert" : "status"}
                      aria-live={feedback.kind === "error" ? "assertive" : "polite"}
                      style={{
                        ...text(
                          12,
                          feedback.kind === "error"
                            ? "var(--signal-danger, var(--goat2-danger))"
                            : MUTED,
                        ),
                        overflowWrap: "anywhere",
                      }}
                    >
                      <HostErrorText message={feedback.message} />
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}
