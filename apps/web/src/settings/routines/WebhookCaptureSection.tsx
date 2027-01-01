// Capture mode (deliveries are kept as a sample and start no agent run) and the last sample it caught.
import type { WebLocale } from "../../i18n/index.ts";
import { INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { MONO_TEXT } from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import { formatRoutineTimestamp, type RoutineWebhookSchedule } from "./types.ts";
import { CaptureIcon, CheckIcon, CrossIcon } from "./WebhookIcons.tsx";
import { formatJsonPreview } from "./webhookPresets.ts";

export function WebhookCaptureSection({
  routineId,
  routineTitle,
  schedule,
  locale,
  copy,
  disabled,
  onToggle,
}: {
  readonly routineId: string;
  readonly routineTitle: string;
  readonly schedule: RoutineWebhookSchedule;
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  readonly disabled: boolean;
  readonly onToggle: (next: boolean) => void;
}) {
  const captureModeOn = schedule.captureMode === true;
  const capturedSample = schedule.capturedSample ?? null;

  return (
    <div
      data-webhook-capture-section={routineId}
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
          disabled={disabled}
          label={copy.webhook.captureModeToggleLabel(routineTitle)}
          onChange={onToggle}
        />
      </div>

      {captureModeOn || capturedSample ? (
        <div
          data-webhook-captured-sample={routineId}
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 6,
            padding: "10px 12px",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            backgroundColor: "var(--surface-code-well)",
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
                      borderRadius: "max(1px, calc(var(--radius-mark) - 2px))",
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
                borderRadius: "var(--radius-mark)",
                backgroundColor: "var(--surface-code-well)",
                maxHeight: 180,
                overflow: "auto",
                whiteSpace: "pre-wrap",
                wordBreak: "break-word",
              }}
            >
              {formatJsonPreview(capturedSample.payload)}
            </pre>
          ) : (
            <span style={text(12, MUTED)}>{copy.webhook.captureSampleWaiting}</span>
          )}
        </div>
      ) : null}
    </div>
  );
}
