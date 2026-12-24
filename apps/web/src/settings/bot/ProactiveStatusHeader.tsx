// The one-glance state at the top of the Proactive settings card: Active, Paused, Quiet hours active or Off, the next
// briefing, today's token use once the host has reported it, and the way to Notifications > Quiet hours.
import type { ReactNode } from "react";
import type { ProactiveBotSettings, ProactiveStatusSnapshot, QuietHoursSettings } from "@goat2/contracts-rs";
import { isQuietHoursActive } from "@goat2/client";
import { formatProactiveDateTime } from "../../bot-home/proactiveClient.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";

export function ProactiveStatusHeader({
  settings,
  status,
  quietHours,
  nowMs,
}: {
  readonly settings: ProactiveBotSettings;
  readonly status: ProactiveStatusSnapshot | null;
  readonly quietHours: QuietHoursSettings | undefined;
  readonly nowMs: number;
}): ReactNode {
  const tr = useWebT();
  const locale = useWebLocale();
  const navigate = useNavigate();
  const off = !settings.enabled || settings.proactivityLevel === "off";
  const paused = settings.paused || (settings.pausedUntilMs ?? 0) > nowMs;
  const state = off ? "off" : paused ? "paused" : isQuietHoursActive(quietHours, nowMs) ? "quiet" : "active";
  const stateLabel =
    state === "off"
      ? tr("settings.bot.proactive.statusOff")
      : state === "paused"
        ? tr("settings.bot.proactive.statusPaused")
        : state === "quiet"
          ? tr("settings.bot.proactive.statusQuiet")
          : tr("settings.bot.proactive.statusActive");
  const nextAtMs = !off && !paused && settings.morningBriefingEnabled ? status?.nextBriefingAtMs : undefined;
  const number = new Intl.NumberFormat(locale);

  return (
    <div
      data-proactive-status-header={state}
      style={{
        alignItems: "center",
        backgroundColor: "var(--surface-code-well)",
        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
        color: "var(--fg-muted)",
        display: "flex",
        flexWrap: "wrap",
        fontSize: 12,
        fontVariantNumeric: "tabular-nums",
        gap: "4px 14px",
        lineHeight: "16px",
        padding: "8px 12px",
      }}
    >
      <span role="status" style={{ color: "var(--fg-primary)", fontWeight: 600 }}>{stateLabel}</span>
      {nextAtMs !== undefined ? (
        <span data-proactive-next-briefing="">
          {tr("settings.bot.proactive.statusNext", { time: formatProactiveDateTime(nextAtMs, locale) })}
        </span>
      ) : null}
      {status ? (
        <span data-proactive-token-usage="">
          {tr("settings.bot.proactive.statusTokens", {
            used: number.format(status.dailyTokensUsed),
            budget: number.format(status.dailyTokenBudget),
          })}
        </span>
      ) : null}
      <button
        type="button"
        data-proactive-quiet-hours-link=""
        onClick={() => void navigate({ to: "/settings/general", search: { tab: "notifications" }, hash: "quiet-hours" })}
        style={{
          appearance: "none",
          background: "transparent",
          border: 0,
          color: "inherit",
          cursor: "pointer",
          font: "inherit",
          marginInlineStart: "auto",
          padding: 0,
          textDecoration: "underline",
          textUnderlineOffset: 2,
        }}
      >
        {tr("settings.bot.proactive.quietHoursLink")}
      </button>
    </div>
  );
}
