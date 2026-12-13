import "../i18n/groups/contextUsage.ts";
import { HostErrorText } from "../i18n/HostErrorText";
// Thread context window usage ring (Wave 2C): visualizes live `ThreadView.usage` (`thread_usage` frames from
// store.ts) with fallback to `ThreadCard.contextUsage`. Modeled on GOAT v1 `ContextWindowMeter.tsx` &
// `ContextWindowMeter.logic.ts` (@916b5ccc1b2), styled with neutral Paper design tokens so it renders cleanly in
// both ThreadMode and BotChat without [data-v1] CSS dependencies.
import { useEffect, useRef, useState } from "react";
import { summarizeComposerContextBudget, type ComposerContextBudgetTier } from "@goat2/client";
import {
  PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
  isPreCompactionRecommended,
} from "@goat2/client/pre-compaction";
import { useWebLocale, useWebT } from "../i18n/index.ts";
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
  readonly tier: ComposerContextBudgetTier;
  readonly overloaded: boolean;
  readonly compactsAutomatically: boolean;
  readonly autoCompactThreshold: number | null;
  readonly autoCompactRatio: number | null;
  readonly costLabel: string | null;
}

export function formatContextTokens(tokens: number | null | undefined): string {
  if (tokens === null || tokens === undefined || !Number.isFinite(tokens) || tokens < 0) return "0";
  if (tokens < 1_000) return String(Math.round(tokens));
  if (tokens < 10_000) return `${(tokens / 1_000).toFixed(1).replace(/\.0$/, "")}k`;
  if (tokens < 999_500) return `${Math.round(tokens / 1_000)}k`;
  return `${(tokens / 1_000_000).toFixed(1).replace(/\.0$/, "")}m`;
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
  fallbackMaxTokens?: number | null,
): ContextUsageSummary | null {
  if (!usage || !Number.isFinite(usage.usedTokens)) return null;
  const usedTokens = Math.max(0, usage.usedTokens);
  const maxTokens =
    typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
      ? usage.maxTokens
      : typeof fallbackMaxTokens === "number" && Number.isFinite(fallbackMaxTokens) && fallbackMaxTokens > 0
        ? fallbackMaxTokens : null;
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
    usage.autoCompactThreshold > 0 &&
    (maxTokens === null || usage.autoCompactThreshold <= maxTokens)
      ? usage.autoCompactThreshold
      : null;
  const budget = summarizeComposerContextBudget({ usedTokens, maxTokens });
  const autoCompactRatio =
    autoCompactThreshold !== null && maxTokens !== null
      ? autoCompactThreshold / maxTokens
      : null;
  return {
    usedTokens,
    maxTokens,
    usedPercentage,
    formattedUsedPercentage: formatContextPercentage(usedPercentage),
    formattedRemainingPercentage: formatContextRemainingPercentage(usedPercentage),
    totalProcessedTokens,
    tier: budget.tier,
    overloaded: usedPercentage !== null && usedPercentage > 90,
    compactsAutomatically: usage.compactsAutomatically ?? (fallbackMaxTokens != null && fallbackMaxTokens > 0),
    autoCompactThreshold,
    autoCompactRatio,
    costLabel: formatContextCost(usage.cost),
  };
}

export function ContextUsageRing(props: {
  /** Live ThreadView.usage.usage or fallback ThreadCard.contextUsage; null before first report. */
  readonly usage: ThreadTokenUsageSnapshot | null | undefined;
  readonly modelName?: string | null | undefined;
  readonly unreportedMessage?: string | undefined;
  readonly fallbackMaxTokens?: number | null | undefined;
  readonly onCompact?: (() => void) | undefined;
  readonly compactDisabled?: boolean | undefined;
  readonly compactBusy?: boolean | undefined;
  readonly compactDisabledReason?: string | null | undefined;
  readonly compactError?: string | null | undefined;
  readonly preCompactionRecommended?: boolean | undefined;
  readonly onPreCompactFork?: (() => void) | undefined;
  readonly preCompactForkDisabled?: boolean | undefined;
  readonly preCompactForkBusy?: boolean | undefined;
  readonly preCompactForkError?: string | null | undefined;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const [open, setOpen] = useState(false);
  const anchor = useRef<HTMLSpanElement | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelClose = () => { if (timer.current !== null) clearTimeout(timer.current); timer.current = null; };
  const closeLater = () => { cancelClose(); timer.current = setTimeout(() => setOpen(false), 150); };
  const preCompactEligible =
    props.preCompactionRecommended ??
    isPreCompactionRecommended(props.usage, props.fallbackMaxTokens);
  const showPreCompactFork = Boolean(props.onPreCompactFork && preCompactEligible);
  const interactivePopover = Boolean(props.onCompact || showPreCompactFork);
  const openAndFocus = () => {
    cancelClose();
    setOpen(true);
    if (interactivePopover) {
      requestAnimationFrame(() => {
        const target =
          document.querySelector<HTMLButtonElement>("[data-context-precompact-fork-button]") ??
          document.querySelector<HTMLButtonElement>("[data-context-compact-button]");
        target?.focus();
      });
    }
  };
  // ratchet-allow react-effect-hooks -- Subscribe to Escape and clean up the close timer.
  useEffect(() => {
    if (open) {
      const onKey = (event: KeyboardEvent) => {
        if (event.isComposing || event.key === "Process" || event.keyCode === 229) return;
        if (event.key === "Escape" && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
          event.preventDefault();
          event.stopPropagation();
          anchor.current?.querySelector("button")?.focus();
          setOpen(false);
        }
      };
      document.addEventListener("keydown", onKey, true);
      return () => { document.removeEventListener("keydown", onKey, true); cancelClose(); };
    }
    return cancelClose;
  }, [open]);
  const summary = summarizeContextUsage(props.usage, props.fallbackMaxTokens);
  const threshold = summary?.autoCompactThreshold;
  const ceiling = open && summary?.autoCompactRatio != null
    ? new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 }).format(summary.autoCompactRatio)
    : null;
  const miss = props.usage?.cacheMissCause;
  const unreported = props.unreportedMessage ?? t("context.unreported");

  const radius = 5.75;
  const circumference = 2 * Math.PI * radius;
  const normalizedPct = summary?.usedPercentage ?? 0;
  const dashOffset = circumference * (1 - normalizedPct / 100);

  const ariaLabel =
    summary === null
      ? t("contextUsage.ariaUnreported", { value: unreported })
      : summary.maxTokens !== null && summary.formattedUsedPercentage
        ? t("contextUsage.ariaPercent", { value: summary.formattedUsedPercentage })
        : t("contextUsage.ariaTokens", { value: formatContextTokens(summary.usedTokens) });

  // DESIGN.md monochrome restraint: neutral ink / muted / track for normal & warning tiers; --goat2-danger only for >=90%.
  const trackStroke = summary === null ? "var(--goat2-faint, #8A8A90)" : "var(--goat2-ring-track, #DCDCE0)";
  const progressStroke = summary?.overloaded || summary?.tier === "danger"
    ? "var(--goat2-danger, #D83A3A)"
    : "var(--goat2-ink, #111113)";
  const inlinePct = summary?.formattedUsedPercentage ?? null;
  const inlinePctColor = summary?.overloaded || summary?.tier === "danger"
    ? "var(--goat2-danger, #D83A3A)"
    : "var(--goat2-muted, #5E5E64)";
  const compactTickAngle =
    summary?.autoCompactRatio !== null && summary !== null ? summary.autoCompactRatio * 2 * Math.PI : null;

  return (
    <span
      ref={anchor}
      data-context-usage-ring=""
      data-context-tier={summary?.tier}
      data-context-overloaded={summary?.overloaded ? "true" : undefined}
      style={{ position: "relative", display: "inline-flex", alignItems: "center", flexShrink: 0 }}
    >
      <button
        type="button"
        data-context-usage-btn=""
        aria-label={ariaLabel}
        aria-expanded={open}
        onMouseEnter={() => { cancelClose(); setOpen(true); }}
        onMouseLeave={closeLater}
        onFocus={() => { cancelClose(); setOpen(true); }}
        onBlur={closeLater}
        onClick={openAndFocus}
        style={{
          alignItems: "center",
          background: "transparent",
          border: 0,
          borderRadius: 6,
          cursor: "pointer",
          display: "inline-flex",
          gap: 4,
          height: 24,
          justifyContent: "center",
          minWidth: 24,
          padding: inlinePct !== null ? "0 4px" : 0,
          width: inlinePct !== null ? "auto" : 24,
        }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true" style={{ flexShrink: 0, transform: "rotate(-90deg)" }}>
          <circle cx="8" cy="8" r={radius} fill="none" stroke={trackStroke} strokeWidth="1.75" />
          {summary !== null && summary.usedPercentage !== null ? (
            <circle
              cx="8"
              cy="8"
              r={radius}
              fill="none"
              stroke={progressStroke}
              strokeWidth="1.75"
              strokeLinecap="round"
              strokeDasharray={circumference}
              strokeDashoffset={dashOffset}
              className="transition-[stroke-dashoffset,stroke] duration-500 ease-out motion-reduce:transition-none"
            />
          ) : null}
          {compactTickAngle !== null ? (
            <line
              data-context-autocompact-tick=""
              x1={8 + (radius - 1.5) * Math.cos(compactTickAngle)}
              y1={8 + (radius - 1.5) * Math.sin(compactTickAngle)}
              x2={8 + (radius + 1.5) * Math.cos(compactTickAngle)}
              y2={8 + (radius + 1.5) * Math.sin(compactTickAngle)}
              stroke="var(--goat2-muted, #5E5E64)"
              strokeWidth="1.2"
              strokeLinecap="round"
            />
          ) : null}
        </svg>
        {inlinePct !== null ? (
          <span
            data-context-usage-pct=""
            aria-hidden="true"
            style={{
              color: inlinePctColor,
              fontFamily: '"SF Pro", system-ui, sans-serif',
              fontSize: 11,
              fontWeight: 500,
              fontVariantNumeric: "tabular-nums",
              lineHeight: "14px",
              whiteSpace: "nowrap",
            }}
          >
            {inlinePct}
          </span>
        ) : null}
      </button>
      {open ? (
        // Gap G33: the shared popup root, so the chat column's overflow clip never cuts the popover off.
        <AnchoredPopup anchor={anchor} placement={RING_POPOVER_PLACEMENT} zIndex={50}>
        <div
          role={interactivePopover ? "dialog" : "tooltip"}
          aria-label={interactivePopover ? t("contextUsage.title") : undefined}
          onMouseEnter={cancelClose}
          onMouseLeave={closeLater}
          onFocus={cancelClose}
          onBlur={closeLater}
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
            width: "min(256px, calc(100vw - 32px))",
            boxSizing: "border-box",
            padding: 12,
            whiteSpace: "normal",
          }}
        >
          <div style={{ textAlign: "center", lineHeight: "20px", fontVariantNumeric: "tabular-nums" }}>
          <div style={{ color: "var(--goat2-muted, #5E5E64)" }}>{t("contextUsage.title")}:</div>
          {summary === null ? (
            <div style={{ fontWeight: 500 }}>{unreported}</div>
          ) : summary.maxTokens !== null && summary.formattedUsedPercentage ? (
            <>
              <div style={{ fontWeight: 600, color: summary.overloaded || summary.tier === "danger" ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-ink, #111113)", fontVariantNumeric: "tabular-nums" }}>
                {t("contextUsage.percent", { used: summary.formattedUsedPercentage, remaining: summary.formattedRemainingPercentage ?? "" })}
              </div>
              <div style={{ color: "var(--goat2-muted, #5E5E64)", fontVariantNumeric: "tabular-nums" }}>
                {t("contextUsage.tokenPair", { used: formatContextTokens(summary.usedTokens), max: formatContextTokens(summary.maxTokens) })}
              </div>
            </>
          ) : (
            <div style={{ fontWeight: 600, fontVariantNumeric: "tabular-nums" }}>
              {t("contextUsage.tokens", { value: formatContextTokens(summary.usedTokens) })}
            </div>
          )}
          </div>
          {summary?.totalProcessedTokens !== null && summary !== null ? (
            <div style={{ display: "flex", justifyContent: "space-between", gap: 12, marginTop: 6, paddingTop: 6, borderTop: "1px solid var(--goat2-border, #ECECEE)", color: "var(--goat2-muted, #5E5E64)", fontSize: 12, fontVariantNumeric: "tabular-nums" }}>
              <span>{t("contextUsage.processed")}</span>
              <span>{formatContextTokens(summary.totalProcessedTokens)}</span>
            </div>
          ) : null}
          {summary?.costLabel ? (
            <div style={{ display: "flex", justifyContent: "space-between", gap: 12, marginTop: 2, color: "var(--goat2-muted, #5E5E64)", fontSize: 12, fontVariantNumeric: "tabular-nums" }}>
              <span>{t("context.cost")}</span>
              <span>{summary.costLabel}</span>
            </div>
          ) : null}
          {miss ? (
            <div data-context-cache-miss="" style={{ display: "flex", justifyContent: "space-between", gap: 8, color: "var(--fg-muted)", marginTop: 6 }}>
              <span>{t("contextUsage.cacheMiss")}</span>
              <span>{cacheMissLabel(miss, t)}</span>
            </div>
          ) : null}
          {summary?.compactsAutomatically ? (
            <div data-context-ceiling={ceiling ?? undefined} style={{ marginTop: 6, color: "var(--fg-muted)", fontSize: 12, lineHeight: 1.4 }}>
              {threshold && ceiling
                ? t("contextUsage.autoThresholdPercent", { value: threshold.toLocaleString(locale), percent: ceiling })
                : threshold
                  ? t("contextUsage.autoThreshold", { value: threshold.toLocaleString(locale) })
                  : props.modelName
                    ? t("contextUsage.autoModel", { model: props.modelName })
                    : t("contextUsage.auto")}
            </div>
          ) : null}
          {props.onCompact ? <div style={{ marginTop: 8 }}>
            <button type="button" data-context-compact-button disabled={props.compactDisabled || props.compactBusy} onClick={props.onCompact} style={{ alignItems: "center", background: "transparent", border: "1px solid var(--goat2-border, #ECECEE)", borderRadius: 6, color: "var(--goat2-ink, #111113)", cursor: "pointer", display: "flex", fontSize: 12, fontWeight: 500, gap: 6, height: 26, justifyContent: "center", opacity: props.compactDisabled || props.compactBusy ? 0.55 : 1, width: "100%" }}>
              <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true"><path d="M8 3v5H3m13-5v5h5M8 21v-5H3m13 5v-5h5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" /></svg>
              {props.compactBusy ? t("context.compacting") : t("contextUsage.compact")}
            </button>
            {props.compactDisabled && props.compactDisabledReason ? <div style={{ color: "var(--goat2-faint, #8A8A90)", fontSize: 12, lineHeight: "15px", marginTop: 4 }}>{props.compactDisabledReason}</div> : null}
            {props.compactError ? <div role="alert" style={{ color: "var(--goat2-danger, #D83A3A)", fontSize: 12, lineHeight: "15px", marginTop: 4 }}><HostErrorText message={props.compactError} /></div> : null}
          </div> : null}
          {showPreCompactFork ? (
            <div style={{ marginTop: 8, paddingTop: 8, borderTop: "1px solid var(--goat2-border)" }}>
              <div style={{ color: "var(--goat2-muted)", fontSize: 11, lineHeight: "15px", marginBottom: 6 }}>
                {t("contextUsage.preCompactHint", { threshold: Math.round(PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD * 100) })}
              </div>
              <button
                type="button"
                data-context-precompact-fork-button=""
                disabled={props.preCompactForkDisabled || props.preCompactForkBusy}
                onClick={props.onPreCompactFork}
                style={{
                  alignItems: "center",
                  background: "transparent",
                  border: "1px solid var(--goat2-border)",
                  borderRadius: 6,
                  color: "var(--goat2-ink)",
                  cursor: "pointer",
                  display: "flex",
                  fontSize: 12,
                  fontWeight: 500,
                  gap: 6,
                  height: 26,
                  justifyContent: "center",
                  opacity: props.preCompactForkDisabled || props.preCompactForkBusy ? 0.55 : 1,
                  width: "100%",
                }}
              >
                <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M6 3v12m12-9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm12-12a9 9 0 0 1-9 9" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
                {props.preCompactForkBusy ? t("contextUsage.preCompactForking") : t("contextUsage.preCompactFork")}
              </button>
              {props.preCompactForkError ? (
                <div role="alert" style={{ color: "var(--goat2-danger)", fontSize: 12, lineHeight: "15px", marginTop: 4 }}>
                  <HostErrorText message={props.preCompactForkError} />
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
        </AnchoredPopup>
      ) : null}
    </span>
  );
}

function cacheMissLabel(cause: string, t: ReturnType<typeof useWebT>): string {
  switch (cause) {
    case "messages_changed": return t("contextUsage.messagesChanged");
    case "tools_changed": return t("contextUsage.toolsChanged");
    case "system_prompt_changed": return t("contextUsage.systemChanged");
    case "model_changed": return t("contextUsage.modelChanged");
    case "cache_expired": return t("contextUsage.expired");
    case "cold_start": return t("contextUsage.cold");
    case "prompt_changed": return t("contextUsage.promptChanged");
    case "cache_evicted": return t("contextUsage.evicted");
    default: return t("contextUsage.unknownCause");
  }
}
