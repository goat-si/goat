// Thread context window usage ring (Wave 2C): visualizes live `ThreadView.usage` (`thread_usage` frames from
// store.ts) with fallback to `ThreadCard.contextUsage`. Modeled on GOAT v1 `ContextWindowMeter.tsx` &
// `ContextWindowMeter.logic.ts` (@916b5ccc1b2), styled with neutral Paper design tokens so it renders cleanly in
// both ThreadMode and BotChat without [data-v1] CSS dependencies.
import { useRef, useState } from "react";
import { AnchoredPopup } from "../popup/AnchoredPopup.tsx";
import type { ThreadTokenUsageSnapshot } from "../host/wire.ts";

const RING_POPOVER_PLACEMENT = { side: "top", align: "end", gap: 6 } as const;

export interface ContextUsageSummary {
  readonly usedTokens: number;
  readonly maxTokens: number | null;
  readonly usedPercentage: number | null;
  readonly formattedUsedPercentage: string | null;
  readonly formattedRemainingPercentage: string | null;
  readonly totalProcessedTokens: number | null;
  readonly overloaded: boolean;
  readonly compactsAutomatically: boolean;
  readonly autoCompactThreshold: number | null;
  readonly costLabel: string | null;
}

export function formatContextTokens(tokens: number | null | undefined): string {
  if (tokens === null || tokens === undefined || !Number.isFinite(tokens) || tokens < 0) return "0";
  if (tokens >= 1_000_000) {
    const val = tokens / 1_000_000;
    return `${val >= 10 ? val.toFixed(0) : val.toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (tokens >= 1_000) {
    const val = tokens / 1_000;
    return `${val >= 100 ? val.toFixed(0) : val.toFixed(1).replace(/\.0$/, "")}k`;
  }
  return String(Math.round(tokens));
}

export function formatContextPercentage(value: number | null): string | null {
  if (value === null || !Number.isFinite(value)) return null;
  if (value < 10) return `${value.toFixed(1).replace(/\.0$/, "")}%`;
  return `${Math.round(value)}%`;
}

/** Remaining share rounded identically to used share so used + left always sums to 100% (v1 ContextWindowMeter.logic.ts). */
export function formatContextRemainingPercentage(usedPercentage: number | null): string | null {
  if (usedPercentage === null || !Number.isFinite(usedPercentage)) return null;
  const precise = usedPercentage < 10;
  const shownUsed = precise ? Math.round(usedPercentage * 10) / 10 : Math.round(usedPercentage);
  const remaining = Math.max(0, Math.round((100 - shownUsed) * 10) / 10);
  return `${remaining.toFixed(precise ? 1 : 0).replace(/\.0$/, "")}%`;
}

export function formatContextCost(cost: ThreadTokenUsageSnapshot["cost"]): string | null {
  if (!cost || !Number.isFinite(cost.amount)) return null;
  const digits = Math.abs(cost.amount) > 0 && Math.abs(cost.amount) < 0.01 ? 4 : 2;
  return `${cost.currency} ${cost.amount.toFixed(digits)}`;
}

export function summarizeContextUsage(
  usage: ThreadTokenUsageSnapshot | null | undefined,
): ContextUsageSummary | null {
  if (!usage || !Number.isFinite(usage.usedTokens)) return null;
  const usedTokens = Math.max(0, usage.usedTokens);
  const maxTokens =
    typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
      ? usage.maxTokens
      : null;
  const usedPercentage =
    maxTokens !== null ? Math.min(100, Math.max(0, (usedTokens / maxTokens) * 100)) : null;
  const totalProcessedTokens =
    typeof usage.totalProcessedTokens === "number" &&
    Number.isFinite(usage.totalProcessedTokens) &&
    usage.totalProcessedTokens > 0
      ? usage.totalProcessedTokens
      : null;
  const autoCompactThreshold =
    typeof usage.autoCompactThreshold === "number" &&
    Number.isFinite(usage.autoCompactThreshold) &&
    usage.autoCompactThreshold > 0
      ? usage.autoCompactThreshold
      : null;
  return {
    usedTokens,
    maxTokens,
    usedPercentage,
    formattedUsedPercentage: formatContextPercentage(usedPercentage),
    formattedRemainingPercentage: formatContextRemainingPercentage(usedPercentage),
    totalProcessedTokens,
    overloaded: usedPercentage !== null && usedPercentage > 90,
    compactsAutomatically: usage.compactsAutomatically === true,
    autoCompactThreshold,
    costLabel: formatContextCost(usage.cost),
  };
}

export function ContextUsageRing(props: {
  /** Live ThreadView.usage.usage or fallback ThreadCard.contextUsage; null before first report. */
  readonly usage: ThreadTokenUsageSnapshot | null | undefined;
  readonly modelName?: string | null | undefined;
  readonly unreportedMessage?: string | undefined;
}) {
  const [open, setOpen] = useState(false);
  const anchor = useRef<HTMLSpanElement | null>(null);
  const summary = summarizeContextUsage(props.usage);
  const unreported = props.unreportedMessage ?? "No context usage reported yet";

  const radius = 9.75;
  const circumference = 2 * Math.PI * radius;
  const normalizedPct = summary?.usedPercentage ?? 0;
  const dashOffset = circumference * (1 - normalizedPct / 100);

  const ariaLabel =
    summary === null
      ? `Context window: ${unreported}`
      : summary.maxTokens !== null && summary.formattedUsedPercentage
        ? `Context window ${summary.formattedUsedPercentage} used`
        : `Context window ${formatContextTokens(summary.usedTokens)} tokens used`;

  // DESIGN.md tokens: neutral ink / muted / track; warning state only uses --goat2-danger (#D83A3A) with text label.
  const trackStroke = summary === null ? "var(--goat2-faint, #8A8A90)" : "var(--goat2-ring-track, #DCDCE0)";
  const progressStroke = summary?.overloaded ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-ink, #111113)";

  return (
    <span
      ref={anchor}
      data-context-usage-ring=""
      data-context-overloaded={summary?.overloaded ? "true" : undefined}
      style={{ position: "relative", display: "inline-flex", alignItems: "center", flexShrink: 0 }}
    >
      <button
        type="button"
        aria-label={ariaLabel}
        aria-expanded={open}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => setOpen(false)}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onClick={() => setOpen((v) => !v)}
        style={{
          alignItems: "center",
          background: "transparent",
          border: 0,
          borderRadius: 8,
          cursor: "pointer",
          display: "inline-flex",
          height: 28,
          justifyContent: "center",
          padding: 0,
          width: 28,
        }}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" style={{ transform: "rotate(-90deg)" }}>
          <circle cx="12" cy="12" r={radius} fill="none" stroke={trackStroke} strokeWidth="2.75" />
          {summary !== null && summary.usedPercentage !== null ? (
            <circle
              cx="12"
              cy="12"
              r={radius}
              fill="none"
              stroke={progressStroke}
              strokeWidth="2.75"
              strokeLinecap="round"
              strokeDasharray={circumference}
              strokeDashoffset={dashOffset}
            />
          ) : null}
        </svg>
      </button>
      {open ? (
        // Gap G33: the shared popup root, so the chat column's overflow clip never cuts the popover off.
        <AnchoredPopup anchor={anchor} placement={RING_POPOVER_PLACEMENT} zIndex={50}>
        <div
          role="tooltip"
          data-context-usage-popover=""
          style={{
            backgroundColor: "var(--goat2-popover, #FFFFFF)",
            border: "1px solid var(--goat2-border, #ECECEE)",
            borderRadius: 10,
            boxShadow: "var(--goat2-shadow-popover, 0 8px 24px rgba(0, 0, 0, 0.12))",
            color: "var(--goat2-ink, #111113)",
            fontFamily: '"SF Pro", system-ui, sans-serif',
            fontSize: 12,
            lineHeight: "18px",
            minWidth: 200,
            maxWidth: "min(280px, 80vw)",
            padding: "8px 10px",
            whiteSpace: "normal",
          }}
        >
          <div style={{ color: "var(--goat2-muted, #5E5E64)", fontSize: 11, marginBottom: 2 }}>Context window</div>
          {summary === null ? (
            <div style={{ fontWeight: 500 }}>{unreported}</div>
          ) : summary.maxTokens !== null && summary.formattedUsedPercentage ? (
            <>
              <div style={{ fontWeight: 600, color: summary.overloaded ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-ink, #111113)", fontVariantNumeric: "tabular-nums" }}>
                {summary.formattedUsedPercentage} used ({summary.formattedRemainingPercentage} left)
              </div>
              <div style={{ color: "var(--goat2-muted, #5E5E64)", fontVariantNumeric: "tabular-nums" }}>
                {formatContextTokens(summary.usedTokens)} / {formatContextTokens(summary.maxTokens)} tokens
              </div>
            </>
          ) : (
            <div style={{ fontWeight: 600, fontVariantNumeric: "tabular-nums" }}>
              {formatContextTokens(summary.usedTokens)} tokens used
            </div>
          )}
          {summary?.totalProcessedTokens !== null && summary !== null ? (
            <div style={{ display: "flex", justifyContent: "space-between", gap: 12, marginTop: 6, paddingTop: 6, borderTop: "1px solid var(--goat2-border, #ECECEE)", color: "var(--goat2-muted, #5E5E64)", fontSize: 11, fontVariantNumeric: "tabular-nums" }}>
              <span>Total processed</span>
              <span>{formatContextTokens(summary.totalProcessedTokens)}</span>
            </div>
          ) : null}
          {summary?.costLabel ? (
            <div style={{ display: "flex", justifyContent: "space-between", gap: 12, marginTop: 2, color: "var(--goat2-muted, #5E5E64)", fontSize: 11, fontVariantNumeric: "tabular-nums" }}>
              <span>Cost</span>
              <span>{summary.costLabel}</span>
            </div>
          ) : null}
          {summary?.compactsAutomatically ? (
            <div style={{ marginTop: 6, color: "var(--goat2-faint, #8A8A90)", fontSize: 11, lineHeight: "15px" }}>
              {summary.autoCompactThreshold
                ? `Compacts automatically around ${summary.autoCompactThreshold.toLocaleString("en-US")} tokens.`
                : props.modelName
                  ? `Context for ${props.modelName} compacts automatically when needed.`
                  : "Context compacts automatically when needed."}
            </div>
          ) : null}
        </div>
        </AnchoredPopup>
      ) : null}
    </span>
  );
}
