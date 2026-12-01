// Calm, honest status banners for host connectivity, host crashes/fences, and engine rate/usage-limit exhaustion
// (Wave 2C). Follows DESIGN.md rules: neutral Paper surface (#F7F7F8), hairline border (#ECECEE), ink text (#111113),
// and explicit text/glyph state so every status is readable without relying on color alone.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ConnectionState } from "../host/transport.ts";
import type { LogLine, ThreadCard } from "../host/wire.ts";
import { FENCED_TEXT } from "../host/store.ts";
import type { UsageSelection } from "../agents/usageSelection.ts";
import {
  COMPOSER_USAGE_THRESHOLD_PERCENT,
  deriveComposerUsageThreshold,
  type ComposerUsageThresholdLevel,
  type ComposerUsageThresholdState,
} from "../composer/usageThreshold.ts";
import { requestToggleModelPicker } from "../ui-state/v1ShortcutsDispatch.ts";
import type { MouseEvent, ReactNode } from "react";

export {
  COMPOSER_USAGE_THRESHOLD_PERCENT,
  deriveComposerUsageThreshold,
  type ComposerUsageThresholdLevel,
  type ComposerUsageThresholdState,
};

export type StatusBannerKind = "offline" | "reconnecting" | "host-crash" | "fenced" | "rate-limit";

export interface StatusBannerItem {
  readonly id: string;
  readonly kind: StatusBannerKind;
  readonly label: string;
  readonly detail: string;
  readonly urgent?: boolean;
  readonly recovery?: "switch-model" | "retry-or-switch" | undefined;
}

const RATE_LIMIT_RE =
  /\b(?:rate[\s_-]*limit(?:ed)?|usage[\s_-]*limit|quota[\s_-]*(?:exceeded|exhausted|reached)|too many requests|429|capacity exhausted|overloaded_error)\b/i;

/** Extracts a rate-limit / usage-limit reason from the latest run's log lines when that run failed. */
export function detectRunRateLimitMessage(
  lines: ReadonlyArray<LogLine> | undefined,
  cardStatus?: ThreadCard["status"] | null,
): string | null {
  if (!lines || lines.length === 0) return null;
  let lastRunId: string | null = null;
  let lastRunOutcome: string | null = null;
  let lastRunReason: string | null = null;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!;
    if (line.type === "run.finished") {
      lastRunId = line.runId;
      lastRunOutcome = line.outcome;
      lastRunReason = line.reason?.trim() || null;
      break;
    }
    if (line.type === "run.started") {
      // A newer run has started since any previous failure; don't show a stale rate-limit banner.
      return null;
    }
  }
  if (lastRunOutcome !== "failed" && cardStatus !== "failed") return null;
  if (lastRunReason && RATE_LIMIT_RE.test(lastRunReason)) {
    return lastRunReason;
  }
  if (lastRunId) {
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i]!;
      if (line.type === "item.completed" && line.runId === lastRunId && isKnownTurnItem(line.item)) {
        if (line.item.type === "error") {
          const failure = line.item.failure;
          const failureClass = (failure as { class?: string } | undefined)?.class ?? "";
          const failureCode = (failure as { code?: string | null } | undefined)?.code ?? "";
          const failureMsg = (failure as { message?: string } | undefined)?.message ?? "";
          if (
            failureClass === "rate_limit" ||
            failureClass === "usage_limit" ||
            RATE_LIMIT_RE.test(failureCode) ||
            RATE_LIMIT_RE.test(failureMsg)
          ) {
            return failureMsg.trim() || "The model provider reported a rate or usage limit.";
          }
        }
      }
    }
  }
  return null;
}

export function deriveStatusBanners(input: {
  readonly connection: ConnectionState;
  readonly everConnected?: boolean | undefined;
  readonly disconnectCount?: number | undefined;
  readonly intentionallyClosed?: boolean | undefined;
  readonly demo?: string | null | undefined;
  readonly fenced?: boolean | undefined;
  readonly providerUsage?: UsageSelection | null | undefined;
  readonly lines?: ReadonlyArray<LogLine> | undefined;
  readonly cardStatus?: ThreadCard["status"] | null | undefined;
}): ReadonlyArray<StatusBannerItem> {
  const items: StatusBannerItem[] = [];
  const everConnected = input.everConnected === true;
  const disconnectCount = input.disconnectCount ?? 0;

  if (input.connection === "closed") {
    if (input.intentionallyClosed === true) {
      // Clean client shutdown: do not show an alarming host-crash or reconnect banner.
    } else if (everConnected || disconnectCount > 0) {
      items.push({
        id: "host-crash",
        kind: "host-crash",
        label: "Host disconnected",
        detail: "Connection to GOAT host was lost. Reconnecting automatically — unsent messages wait safely here.",
        urgent: true,
      });
    } else if (!input.demo) {
      items.push({
        id: "offline",
        kind: "offline",
        label: "Offline",
        detail: "Not connected to GOAT host. Messages you send will wait here until it connects.",
      });
    }
  } else if (input.connection === "connecting" && everConnected) {
    items.push({
      id: "reconnecting",
      kind: "reconnecting",
      label: "Reconnecting",
      detail: "Restoring connection to GOAT host…",
    });
  }

  if (input.fenced) {
    items.push({
      id: "fenced",
      kind: "fenced",
      label: "Thread stopped",
      detail: FENCED_TEXT,
      urgent: true,
    });
  }

  const usageExhausted =
    input.providerUsage?.state === "value" &&
    !input.providerUsage.stale &&
    (input.providerUsage.exhausted || input.providerUsage.remainingPercent === 0);
  const runRateLimit = detectRunRateLimitMessage(input.lines, input.cardStatus);

  if (usageExhausted && input.providerUsage) {
    const parsedReset = input.providerUsage.resetsAt ? Date.parse(input.providerUsage.resetsAt) : Number.NaN;
    const resetText = Number.isFinite(parsedReset)
      ? ` Resets ${new Date(parsedReset).toLocaleString()}.`
      : "";
    items.push({
      id: "rate-limit-usage",
      kind: "rate-limit",
      label: "Usage limit reached",
      detail: `${input.providerUsage.label ?? "Provider usage"} is exhausted.${resetText} Switch models or wait for reset.`,
      recovery: "switch-model",
    });
  } else if (runRateLimit) {
    items.push({
      id: "rate-limit-run",
      kind: "rate-limit",
      label: "Rate limit",
      detail: runRateLimit,
      recovery: "retry-or-switch",
    });
  }

  return items;
}

const RECOVERY_BUTTON_STYLE = {
  backgroundColor: "var(--goat2-bg, #FFFFFF)",
  border: "1px solid var(--goat2-card-border, #E2E2E2)",
  borderRadius: 6,
  color: "var(--goat2-ink, #111113)",
  cursor: "pointer",
  fontSize: 11,
  fontWeight: 500,
  lineHeight: "16px",
  padding: "2px 8px",
  whiteSpace: "nowrap",
} as const;

function openModelPickerForTrigger(
  event: MouseEvent<HTMLButtonElement>,
  onSwitchModel?: (() => void) | undefined,
): void {
  if (onSwitchModel) {
    onSwitchModel();
    return;
  }
  const target = event.currentTarget;
  const doc = target.ownerDocument ?? (typeof document !== "undefined" ? document : null);
  if (doc?.querySelector?.("[data-model-panel]")) {
    return;
  }
  const inSideChat = Boolean(
    target.closest?.('[data-side-chat-surface], [data-right-panel="side-chat"]'),
  );
  requestToggleModelPicker({ inSideChat, doc });
}

export function ComposerUsageChip(props: {
  readonly usage: UsageSelection | null | undefined;
  readonly onSwitchModel?: (() => void) | undefined;
}) {
  const state = deriveComposerUsageThreshold(props.usage);
  if (!state) return null;
  const handleSwitchModel = (event: MouseEvent<HTMLButtonElement>) =>
    openModelPickerForTrigger(event, props.onSwitchModel);
  return (
    <button
      type="button"
      data-composer-usage-chip={state.level}
      aria-label={state.detail}
      onClick={handleSwitchModel}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
        border: "1px solid var(--goat2-border, #ECECEE)",
        borderRadius: 999,
        color: "var(--goat2-ink, #111113)",
        cursor: "pointer",
        display: "inline-flex",
        fontFamily: '"SF Pro", system-ui, sans-serif',
        fontSize: 11,
        fontWeight: 500,
        gap: 5,
        lineHeight: "16px",
        padding: "2px 8px",
        whiteSpace: "nowrap",
      }}
    >
      <span
        aria-hidden="true"
        style={{
          backgroundColor:
            state.level === "exhausted"
              ? "var(--goat2-danger, #D83A3A)"
              : "var(--goat2-muted, #5E5E64)",
          borderRadius: "50%",
          flexShrink: 0,
          height: 6,
          width: 6,
        }}
      />
      <span>{state.label}</span>
    </button>
  );
}

export function StatusBanners(props: {
  readonly items: ReadonlyArray<StatusBannerItem>;
  readonly maxWidth?: number;
  readonly paddingInline?: number | string;
  readonly workspace?: ReactNode;
  readonly onSwitchModel?: (() => void) | undefined;
  readonly onRetry?: (() => void) | undefined;
}) {
  if (props.items.length === 0 && !props.workspace) return null;
  const handleSwitchModel = (event: MouseEvent<HTMLButtonElement>) =>
    openModelPickerForTrigger(event, props.onSwitchModel);
  return (
    <div
      data-status-banners=""
      style={{
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        gap: 6,
        margin: "0 auto 6px",
        maxWidth: props.maxWidth ?? 672,
        paddingInline: props.paddingInline ?? 24,
        width: "100%",
      }}
    >
      {props.items.map((item) => {
        const showRecovery = item.kind === "rate-limit" || item.recovery !== undefined;
        return (
          <div
            key={item.id}
            role={item.urgent ? "alert" : "status"}
            data-status-banner={item.kind}
            data-thread-fenced={item.kind === "fenced" ? "" : undefined}
            style={{
              alignItems: "flex-start",
              backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
              border: "1px solid var(--goat2-border, #ECECEE)",
              borderRadius: 8,
              boxSizing: "border-box",
              color: "var(--goat2-ink, #111113)",
              display: "flex",
              fontFamily: '"SF Pro", system-ui, sans-serif',
              fontSize: 12,
              gap: 8,
              lineHeight: "17px",
              padding: "7px 10px",
            }}
          >
            <span
              aria-hidden="true"
              style={{
                backgroundColor: item.urgent ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-muted, #5E5E64)",
                borderRadius: "50%",
                flexShrink: 0,
                height: 6,
                marginTop: 5.5,
                width: 6,
              }}
            />
            <span style={{ minWidth: 0, flex: 1 }}>
              <strong style={{ fontWeight: 600, marginRight: 6 }}>{item.label}</strong>
              <span style={{ color: "var(--goat2-muted, #5E5E64)" }}>{item.detail}</span>
            </span>
            {showRecovery ? (
              <span
                style={{
                  alignItems: "center",
                  display: "inline-flex",
                  flexShrink: 0,
                  gap: 6,
                }}
              >
                {props.onRetry ? (
                  <button
                    type="button"
                    data-status-banner-action="retry"
                    onClick={props.onRetry}
                    style={RECOVERY_BUTTON_STYLE}
                  >
                    Retry
                  </button>
                ) : null}
                <button
                  type="button"
                  data-status-banner-action="switch-model"
                  onClick={handleSwitchModel}
                  style={RECOVERY_BUTTON_STYLE}
                >
                  Switch model
                </button>
              </span>
            ) : null}
          </div>
        );
      })}
      {props.workspace}
    </div>
  );
}
