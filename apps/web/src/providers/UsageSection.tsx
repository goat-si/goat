// The limits a provider account reports: each window's room left, when it resets and when the host last saw it.
import type { ProviderUsageWindow } from "@goat2/contracts-rs";
import { shownQuotaWindows } from "@goat2/client/antigravity-quota";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { localizeUsageWindowLabel } from "../usageWindowLabel.ts";
import { formatAuthClockTime } from "./ProviderRemoteAuthPanel.tsx";
import { FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";
import type { ServerProviderEntry } from "./wire.ts";

function validIsoTime(value: string | undefined): string | null {
  return typeof value === "string" && Number.isFinite(Date.parse(value)) ? value : null;
}

type Translate = ReturnType<typeof useWebT>;

function formatResetCountdown(tr: Translate, deltaMs: number): string {
  if (deltaMs < 60_000) return tr("providers.usage.resetsSoon");
  const totalMins = Math.round(deltaMs / 60_000);
  if (totalMins < 60) return tr("providers.usage.resetsMinutes", { minutes: totalMins });
  const totalHours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (totalHours < 24) return mins > 0 ? tr("providers.usage.resetsHoursMinutes", { hours: totalHours, minutes: mins }) : tr("providers.usage.resetsHours", { hours: totalHours });
  const days = Math.floor(totalHours / 24);
  const hours = totalHours % 24;
  return hours > 0 ? tr("providers.usage.resetsDaysHours", { days, hours }) : tr("providers.usage.resetsDays", { days });
}

/** "Resets in 3h", for a limit that ends later. */
export const resetNote = (tr: Translate, resetMs: number, now: number): string => formatResetCountdown(tr, resetMs - now);

function formatUsageResetNote(tr: Translate, resetMs: number | null, now: number, stale: boolean): string | null {
  if (resetMs === null) return stale ? tr("providers.usage.stale") : null;
  const resetText = resetMs <= now ? tr("providers.usage.resetting") : formatResetCountdown(tr, resetMs - now);
  return stale ? tr("providers.usage.staleWith", { reset: resetText }) : resetText;
}

/** One limit: what is left as text and as a bar. "named" adds the limit's name, for a bar outside a labelled row. */
export function UsageWindowBar({ window: w, now, stale, named = false }: { window: ProviderUsageWindow; now: number; stale: boolean; named?: boolean }) {
  const tr = useWebT();
  const label = localizeUsageWindowLabel(w.label, useWebLocale());
  const clampedUsed = Number.isFinite(w.usedPercent) ? Math.max(0, Math.min(100, w.usedPercent)) : 0;
  const leftPercent = Math.max(0, Math.min(100, Math.round(100 - clampedUsed)));
  const resetsAt = validIsoTime(w.resetsAt);
  const resetMs = resetsAt !== null ? Date.parse(resetsAt) : null;
  const dimmed = stale || (resetMs !== null && resetMs <= now);
  const resetNote = formatUsageResetNote(tr, resetMs, now, stale);
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      {named ? <span style={text(12, MUTED)}>{label}</span> : null}
      <div style={{ alignItems: "baseline", display: "flex", gap: 8, justifyContent: "space-between" }}>
        <span style={text(13, dimmed ? MUTED : INK, 500)}>{tr("providers.usage.left", { percent: leftPercent })}</span>
        {resetNote ? <span style={text(12, FAINT)}>{resetNote}</span> : null}
      </div>
      <div
        role="progressbar"
        aria-label={tr("providers.usage.remainingAria", { label })}
        aria-valuenow={leftPercent}
        aria-valuemin={0}
        aria-valuemax={100}
        style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4, width: "100%" }}
      >
        <div
          style={{
            backgroundColor: dimmed ? "var(--goat2-status-idle, #B4B4B4)" : leftPercent < 20 ? "var(--goat2-danger, #D83A3A)" : INK,
            borderRadius: 99,
            height: 4,
            width: `${leftPercent}%`,
          }}
        />
      </div>
    </div>
  );
}

export function UsageSection({ e, now }: { e: ServerProviderEntry; now: number }) {
  const tr = useWebT();
  const locale = useWebLocale();
  const usage = e.usage;
  if (!usage) return null;
  const checkedAt = validIsoTime(usage.checkedAt);

  if (usage.status === "unavailable") {
    return (
      <Section title={tr("providers.usage.title")}>
        <Row label={tr("providers.usage.limits")}>
          <span style={text(13, MUTED)}>{tr("providers.usage.unavailable")}</span>
        </Row>
        {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
      </Section>
    );
  }

  const windows = Array.isArray(usage.windows) ? shownQuotaWindows(e.driver, usage.windows) : [];
  if (windows.length === 0) return null;
  const isStale = usage.status === "stale";

  return (
    <Section title={tr("providers.usage.title")}>
      {windows.map((w) => (
        <Row key={w.id} label={localizeUsageWindowLabel(w.label, locale)}><UsageWindowBar window={w} now={now} stale={isStale} /></Row>
      ))}
      {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
    </Section>
  );
}
