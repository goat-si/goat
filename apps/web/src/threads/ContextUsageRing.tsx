import "../i18n/groups/contextUsage.ts";
import { HostErrorText } from "../i18n/HostErrorText";
// Thread context window usage ring (Wave 2C): visualizes live `ThreadView.usage` (`thread_usage` frames from
// store.ts) with fallback to `ThreadCard.contextUsage`. Modeled on GOAT v1 `ContextWindowMeter.tsx` &
// `ContextWindowMeter.logic.ts` (@916b5ccc1b2), styled with neutral Paper design tokens so it renders cleanly in
// both ThreadMode and BotChat without [data-v1] CSS dependencies.
import "./contextUsage.css";
import { useEffect, useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import {
  summarizeComposerContextBudget,
  supportsAutoCompactWindow,
  type ComposerContextBudgetTier,
} from "@goat2/client";
import {
  PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
  isPreCompactionRecommended,
} from "@goat2/client/pre-compaction";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { AnchoredPopup } from "../popup/AnchoredPopup.tsx";
import type { ThreadTokenUsageSnapshot } from "../host/wire.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { ContextAutoCompact, ContextProviderScope, NO_AUTO_COMPACT_CHANGE } from "./ContextAutoCompact.tsx";
import { observeVisibleAnimation } from "../uiHelpersEntry.ts";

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

/** Neutral ink until compaction is close, then amber, then danger from 90% of the window (owner request 2026-12-24). */
export function contextUsageTone(summary: ContextUsageSummary | null): "neutral" | "warning" | "danger" {
  if (summary === null) return "neutral";
  if (summary.overloaded || summary.tier === "danger") return "danger";
  const nearCompaction =
    summary.autoCompactThreshold !== null &&
    summary.usedTokens >= summary.autoCompactThreshold * NEAR_COMPACTION_SHARE;
  return summary.tier === "warning" || nearCompaction ? "warning" : "neutral";
}

const NEAR_COMPACTION_SHARE = 0.9;
const TONE_COLOR = {
  neutral: "var(--goat2-ink, #111113)",
  warning: "var(--signal-warning)",
  danger: "var(--goat2-danger, #D83A3A)",
} as const;

export function ContextUsageRing(props: {
  /** Live ThreadView.usage.usage or fallback ThreadCard.contextUsage; null before first report. */
  readonly usage: ThreadTokenUsageSnapshot | null | undefined;
  readonly modelName?: string | null | undefined;
  readonly unreportedMessage?: string | undefined;
  readonly fallbackMaxTokens?: number | null | undefined;
  /** The account this chat runs on, from its own machine's provider list; when it supports auto-compact window config, the popover shows the preset control. */
  readonly provider?: ServerProviderEntry | null | undefined;
  /** The other machine this chat runs on; none for this machine. */
  readonly machine?: MachineRef | null | undefined;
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
  const id = useId();
  const [open, setOpen] = useState(false);
  const [windowChange, setWindowChange] = useState(NO_AUTO_COMPACT_CHANGE);
  const anchor = useRef<HTMLSpanElement | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const popover = useRef<HTMLDivElement | null>(null);
  const pointerInside = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelClose = () => { if (timer.current !== null) clearTimeout(timer.current); timer.current = null; };
  const close = () => { cancelClose(); pointerInside.current = false; setOpen(false); };
  // Some browsers do not focus a pressed button, and pressing plain text moves focus to the page: neither closes the
  // popover while the pointer or the focus is still in it.
  const closeLater = () => {
    cancelClose();
    timer.current = setTimeout(() => {
      if (!pointerInside.current && !popover.current?.contains(document.activeElement)) close();
    }, 150);
  };
  const pointerEnter = () => { pointerInside.current = true; cancelClose(); setOpen(true); };
  const pointerLeave = () => { pointerInside.current = false; closeLater(); };
  const preCompactEligible =
    props.preCompactionRecommended ??
    isPreCompactionRecommended(props.usage, props.fallbackMaxTokens);
  const showPreCompactFork = Boolean(props.onPreCompactFork && preCompactEligible);
  const autoCompactProvider = supportsAutoCompactWindow(props.provider) ? (props.provider ?? null) : null;
  const interactivePopover = Boolean(props.onCompact || showPreCompactFork || autoCompactProvider);
  const openAndFocus = () => {
    cancelClose();
    setOpen(true);
    if (interactivePopover) {
      requestAnimationFrame(() => {
        const target =
          popover.current?.querySelector<HTMLButtonElement>("[data-context-precompact-fork-button]:not(:disabled)") ??
          popover.current?.querySelector<HTMLButtonElement>("[data-context-compact-button]:not(:disabled)") ??
          popover.current?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]') ??
          popover.current?.querySelector<HTMLButtonElement>("button:not(:disabled)") ??
          popover.current;
        target?.focus();
      });
    }
  };
  /** The popover sits at the end of the page, so leaving it by Tab goes back to the ring, its place in the composer. */
  const leaveByTab = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Tab" || event.altKey || event.ctrlKey || event.metaKey) return;
    const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    const edge = event.shiftKey ? buttons[0] : buttons.at(-1);
    if (edge && document.activeElement !== edge && document.activeElement !== event.currentTarget) return;
    if (edge && !event.shiftKey && document.activeElement === event.currentTarget) return;
    event.preventDefault();
    trigger.current?.focus();
    close();
  };
  // ratchet-allow react-effect-hooks -- Subscribe to Escape and clean up the close timer.
  useEffect(() => {
    if (open) {
      const onKey = (event: KeyboardEvent) => {
        if (event.isComposing || event.key === "Process" || event.keyCode === 229) return;
        if (event.key === "Escape" && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
          event.preventDefault();
          event.stopPropagation();
          // Opened by hover while someone types: the caret stays where it is.
          if (popover.current?.contains(document.activeElement)) trigger.current?.focus();
          close();
        }
      };
      document.addEventListener("keydown", onKey, true);
      return () => { document.removeEventListener("keydown", onKey, true); cancelClose(); };
    }
    return cancelClose;
  }, [open]);
  const summary = summarizeContextUsage(props.usage, props.fallbackMaxTokens);
  const threshold = summary?.autoCompactThreshold ?? null;
  const ceiling = open && summary?.autoCompactRatio != null
    ? new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 }).format(summary.autoCompactRatio)
    : null;
  const miss = props.usage?.cacheMissCause;
  const unreported = props.unreportedMessage ?? t("context.unreported");
  const hasPercent = summary !== null && summary.maxTokens !== null && summary.formattedUsedPercentage !== null;

  const radius = 5.75;
  const circumference = 2 * Math.PI * radius;
  const normalizedPct = summary?.usedPercentage ?? 0;
  const dashOffset = circumference * (1 - normalizedPct / 100);

  const ariaLabel =
    summary === null
      ? t("contextUsage.ariaUnreported", { value: unreported })
      : hasPercent
        ? t("contextUsage.ariaPercent", { value: summary.formattedUsedPercentage ?? "" })
        : t("contextUsage.ariaTokens", { value: formatContextTokens(summary.usedTokens) });

  const toneColor = TONE_COLOR[contextUsageTone(summary)];
  const trackStroke = summary === null ? "var(--goat2-faint, #8A8A90)" : "var(--goat2-ring-track, #DCDCE0)";
  const tickDegrees = summary?.autoCompactRatio != null ? summary.autoCompactRatio * 360 : null;

  return (
    <span
      ref={anchor}
      data-context-usage-ring=""
      data-context-tier={summary?.tier}
      data-context-overloaded={summary?.overloaded ? "true" : undefined}
      style={{ position: "relative", display: "inline-flex", alignItems: "center", flexShrink: 0 }}
    >
      <button
        ref={trigger}
        type="button"
        data-context-usage-btn=""
        aria-label={ariaLabel}
        aria-expanded={open}
        onMouseEnter={pointerEnter}
        onMouseLeave={pointerLeave}
        onFocus={() => { cancelClose(); setOpen(true); }}
        onBlur={closeLater}
        onClick={openAndFocus}
        style={{ height: 24, width: 24 }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true" style={{ flexShrink: 0, overflow: "visible", transform: "rotate(-90deg)" }}>
          {tickDegrees !== null ? (
            <mask id={id + "gap"} maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16">
              <rect width="16" height="16" fill="white" />
              <rect x="11" y="6.4" width="5" height="3.2" fill="black" transform={"rotate(" + tickDegrees + " 8 8)"} />
            </mask>
          ) : null}
          <g mask={tickDegrees !== null ? "url(#" + id + "gap)" : undefined}>
            <circle cx="8" cy="8" r={radius} fill="none" stroke={trackStroke} strokeWidth="1.75" />
            {summary !== null && summary.usedPercentage !== null ? (
              <circle
                cx="8"
                cy="8"
                r={radius}
                fill="none"
                stroke={toneColor}
                strokeWidth="1.75"
                strokeLinecap={normalizedPct > 0 ? "round" : "butt"}
                strokeDasharray={circumference}
                strokeDashoffset={dashOffset}
                className="transition-[stroke-dashoffset,stroke] duration-500 ease-out motion-reduce:transition-none"
              />
            ) : null}
          </g>
          {tickDegrees !== null ? (
            <line
              data-context-autocompact-tick=""
              x1="11.7"
              y1="8"
              x2="15.8"
              y2="8"
              transform={"rotate(" + tickDegrees + " 8 8)"}
              stroke="var(--fg-primary)"
              strokeWidth="1.3"
              strokeLinecap="round"
            />
          ) : null}
        </svg>
      </button>
      {open || windowChange.busy ? (
        // The machine's connection outlives the popover while a change is on its way, so its answer still arrives.
        <ContextProviderScope machine={autoCompactProvider ? props.machine : null}>
        {open ? (
        // Gap G33: the shared popup root, so the chat column's overflow clip never cuts the popover off.
        <AnchoredPopup anchor={anchor} placement={RING_POPOVER_PLACEMENT} zIndex={50}>
        <div
          ref={popover}
          role={interactivePopover ? "dialog" : "tooltip"}
          aria-label={interactivePopover ? t("contextUsage.title") : undefined}
          tabIndex={interactivePopover ? -1 : undefined}
          onMouseEnter={pointerEnter}
          onMouseLeave={pointerLeave}
          onFocus={cancelClose}
          onBlur={closeLater}
          onKeyDown={leaveByTab}
          data-context-usage-popover=""
        >
          <div className="context-usage-row">
            <span className="context-usage-title">{t("contextUsage.title")}</span>
            {hasPercent ? (
              <div className="context-usage-percent" style={{ color: toneColor }}>
                <span className="context-usage-sr">
                  {t("contextUsage.percent", { used: summary.formattedUsedPercentage ?? "", remaining: summary.formattedRemainingPercentage ?? "" })}
                </span>
                <span aria-hidden="true">{summary.formattedUsedPercentage}</span>
                <span aria-hidden="true" className="context-usage-left" style={{ fontSize: 12, fontWeight: 400 }}>
                  {t("contextUsage.left", { remaining: summary.formattedRemainingPercentage ?? "" })}
                </span>
              </div>
            ) : null}
          </div>
          {hasPercent ? (
            <div aria-hidden="true" data-context-meter="" className="context-usage-meter">
              {summary.usedTokens > 0 ? <span className="context-usage-meter-fill" style={{ width: normalizedPct + "%", background: toneColor }} /> : null}
              {summary.autoCompactRatio !== null ? <span data-context-meter-pin="" className="context-usage-meter-pin" style={{ insetInlineStart: summary.autoCompactRatio * 100 + "%" }} /> : null}
            </div>
          ) : null}
          <div className="context-usage-strong">
            {summary === null
              ? unreported
              : hasPercent
                ? t("contextUsage.tokenPair", { used: formatContextTokens(summary.usedTokens), max: formatContextTokens(summary.maxTokens) })
                : t("contextUsage.tokens", { value: formatContextTokens(summary.usedTokens) })}
          </div>
          {summary?.compactsAutomatically ? (
            <div data-context-ceiling={ceiling ?? undefined}>
              {threshold !== null && ceiling
                ? t("contextUsage.autoThresholdPercent", { value: formatContextTokens(threshold), percent: ceiling })
                : threshold !== null
                  ? t("contextUsage.autoThreshold", { value: formatContextTokens(threshold) })
                  : props.modelName
                    ? t("contextUsage.autoModel", { model: props.modelName })
                    : t("contextUsage.auto")}
            </div>
          ) : null}
          {summary !== null && (summary.totalProcessedTokens !== null || summary.costLabel || miss) ? (
            <div className="context-usage-section context-usage-details">
              {summary.totalProcessedTokens !== null ? <Detail label={t("contextUsage.processed")} value={formatContextTokens(summary.totalProcessedTokens)} /> : null}
              {summary.costLabel ? <Detail label={t("context.cost")} value={summary.costLabel} /> : null}
              {miss ? <div data-context-cache-miss=""><Detail label={t("contextUsage.cacheMiss")} value={cacheMissLabel(miss, t)} /></div> : null}
            </div>
          ) : null}
          {autoCompactProvider ? (
            <ContextAutoCompact
              provider={autoCompactProvider}
              machine={props.machine}
              hasRun={summary !== null}
              change={windowChange}
              onChange={setWindowChange}
            />
          ) : null}
          {props.onCompact ? (
            <div className="context-usage-section">
              <button
                type="button"
                data-context-compact-button=""
                className="context-usage-action"
                disabled={props.compactDisabled || props.compactBusy}
                aria-busy={props.compactBusy || undefined}
                aria-describedby={props.compactDisabled && props.compactDisabledReason ? id + "why" : undefined}
                onClick={props.onCompact}
              >
                {props.compactBusy ? <BusyGlyph /> : <ActionGlyph path="M8 3v5H3m13-5v5h5M8 21v-5H3m13 5v-5h5" />}
                {props.compactBusy ? t("context.compacting") : t("contextUsage.compact")}
              </button>
              {props.compactDisabled && props.compactDisabledReason && !props.compactBusy ? <div id={id + "why"}>{props.compactDisabledReason}</div> : null}
              {props.compactError ? <div role="alert" className="context-usage-error"><HostErrorText message={props.compactError} /></div> : null}
            </div>
          ) : null}
          {showPreCompactFork ? (
            <div className="context-usage-section">
              <div id={id + "fork"}>{t("contextUsage.preCompactHint", { threshold: Math.round(PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD * 100) })}</div>
              <button
                type="button"
                data-context-precompact-fork-button=""
                className="context-usage-action"
                disabled={props.preCompactForkDisabled || props.preCompactForkBusy}
                aria-busy={props.preCompactForkBusy || undefined}
                aria-describedby={id + "fork"}
                onClick={props.onPreCompactFork}
              >
                {props.preCompactForkBusy
                  ? <BusyGlyph />
                  : <ActionGlyph path="M6 3v12m12-9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm12-12a9 9 0 0 1-9 9" />}
                {props.preCompactForkBusy ? t("contextUsage.preCompactForking") : t("contextUsage.preCompactFork")}
              </button>
              {props.preCompactForkError ? <div role="alert" className="context-usage-error"><HostErrorText message={props.preCompactForkError} /></div> : null}
            </div>
          ) : null}
        </div>
        </AnchoredPopup>
        ) : null}
        </ContextProviderScope>
      ) : null}
    </span>
  );
}

function Detail({ label, value }: { readonly label: string; readonly value: string }) {
  return <div className="context-usage-row"><span>{label}</span><span className="context-usage-strong">{value}</span></div>;
}

function ActionGlyph({ path }: { readonly path: string }) {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
      <path d={path} fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function BusyGlyph() {
  return (
    <svg ref={observeVisibleAnimation} data-context-busy="" width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeDasharray="40 57" />
    </svg>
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
