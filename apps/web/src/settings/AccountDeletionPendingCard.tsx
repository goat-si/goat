// Honest pending-deletion recovery card when Pen persists `delete_intent.json` after a partial failure.
import type { CSSProperties } from "react";
import { RefreshCwIcon, TriangleAlertIcon } from "../solarEntry.ts";
import type { DeleteAccountStep } from "../auth/cloudAccountManage.ts";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { maskAccountId } from "./AccountProfileCard.tsx";
import {
  CardHeader,
  DANGER_CARD_STYLE,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  StatusPill,
  disabledStyle,
} from "./projects/styles.tsx";

const DANGER_BUTTON: CSSProperties = {
  backgroundColor: "var(--danger-fill)",
  border: "1px solid transparent",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "6px 12px",
  flexShrink: 0,
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  ...text(12, "var(--fg-on-danger)", 600),
};
const ROW_WRAP: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const STEP_ROW: CSSProperties = {
  display: "flex",
  alignItems: "baseline",
  justifyContent: "space-between",
  gap: 10,
  paddingTop: 4,
};

export interface AccountDeletionPendingCardProps {
  readonly accountId?: string | null | undefined;
  readonly email?: string | null | undefined;
  readonly inFlight: boolean;
  readonly busy: boolean;
  readonly steps: ReadonlyArray<DeleteAccountStep>;
  readonly error?: string | null | undefined;
  readonly onRetryDeletion: () => void;
  readonly onRefreshStatus?: (() => void) | undefined;
}

export function AccountDeletionPendingCard({
  accountId,
  email,
  inFlight,
  busy,
  steps,
  error,
  onRetryDeletion,
  onRefreshStatus,
}: AccountDeletionPendingCardProps) {
  const webT = useWebT();
  return (
    <section
      aria-label={webT("settings.account.deletionPendingTitle")}
      data-account-deletion-pending-card=""
      style={DANGER_CARD_STYLE}
    >
      <CardHeader
        title={webT("settings.account.deletionPendingTitle")}
        description={webT(
          inFlight
            ? "settings.account.deletionInFlightDetail"
            : "settings.account.deletionPendingDetail",
        )}
        action={
          <StatusPill
            label={webT(inFlight ? "settings.account.deletingBadge" : "settings.account.deletionPendingBadge")}
            tone="danger"
            dot
          />
        }
      />

      {email || accountId ? (
        <div style={SUBTLE_BOX_STYLE}>
          {email ? <div style={text(13, INK, 500)}>{email}</div> : null}
          {accountId ? (
            <div data-pending-account-id="" style={{ ...text(12, MUTED), ...MONO_TEXT }}>
              {maskAccountId(accountId)}
            </div>
          ) : null}
        </div>
      ) : null}

      {steps.length > 0 ? (
        <div data-account-deletion-steps="" style={SUBTLE_BOX_STYLE}>
          <div style={text(12, INK, 600)}>{webT("settings.account.deletionStepsTitle")}</div>
          {steps.map((step) => (
            <div key={step.step} style={STEP_ROW}>
              <span style={{ ...text(12, INK), ...MONO_TEXT }}>{step.step}</span>
              <span
                style={text(
                  12,
                  step.status === "failed"
                    ? "var(--signal-danger, var(--goat2-danger))"
                    : MUTED,
                  step.status === "failed" ? 600 : undefined,
                )}
              >
                {step.detail ? `${step.status} · ${step.detail}` : step.status}
              </span>
            </div>
          ))}
        </div>
      ) : null}

      {error ? (
        <div
          role="alert"
          data-account-deletion-pending-error=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle)",
            border: "1px solid var(--goat2-danger-border)",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            padding: "8px 12px",
            ...text(12, "var(--signal-danger, var(--goat2-danger))"),
          }}
        >
          {error}
        </div>
      ) : null}

      <div style={ROW_WRAP}>
        <button
          type="button"
          data-account-retry-deletion=""
          disabled={busy || inFlight}
          onClick={onRetryDeletion}
          style={{ ...DANGER_BUTTON, ...disabledStyle(busy || inFlight) }}
        >
          <TriangleAlertIcon size={14} />
          <span>
            {inFlight
              ? webT("settings.account.checkingDeletionStatusAction")
              : webT("settings.account.retryDeletionAction")}
          </span>
        </button>
        {onRefreshStatus ? (
          <button
            type="button"
            data-account-refresh-deletion=""
            disabled={busy}
            onClick={onRefreshStatus}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <RefreshCwIcon size={13} />
              <span>{webT("settings.account.refreshStatusAction")}</span>
            </span>
          </button>
        ) : null}
      </div>
    </section>
  );
}
