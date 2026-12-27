// The limits a provider account reports: each window's room left, when it resets and when the host last saw it.
import { useState } from "react";
import { ProviderInstanceId } from "@goat2/contracts";
import type { ProviderUsageWindow } from "@goat2/contracts-rs";
import { shownQuotaWindows } from "@goat2/client/antigravity-quota";
import { ResetCredits } from "../components/usage/UsageLimits.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { V1Boundary } from "../surfaces.ts";
import { localizeUsageWindowLabel } from "../usageWindowLabel.ts";
import { accountCredits, accountResetCredits } from "./accountChanges.ts";
import { useProvidersMachine } from "./context.tsx";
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

/** The limit resets of one account, each used after a confirmation. */
function LimitResets({ e, accountKey, now }: { e: ServerProviderEntry; accountKey: string; now: number }) {
  const resets = e.usage?.resetCredits;
  // The dialog keeps this input, so a sign-in while it is open cannot turn the confirmation into one for the next account.
  const input = { instanceId: ProviderInstanceId.make(e.instanceId), accountKey, ...(resets?.nextCreditId ? { creditId: resets.nextCreditId } : {}) };
  return <V1Boundary><ResetCredits environmentId={GOAT2_ENVIRONMENT_ID} input={input} credits={resets ?? { availableCount: 0 }} now={now} /></V1Boundary>;
}

export function UsageSection({ e, now }: { e: ServerProviderEntry; now: number }) {
  const tr = useWebT();
  const locale = useWebLocale();
  const local = useProvidersMachine() === null;
  const usage = e.usage;
  const resets = accountResetCredits(e);
  // The host uses a reset only for its own Codex accounts, and only for one it can name.
  const accountKey = local && e.driver === "codex" ? usage?.accountKey : undefined;
  const account = accountKey && e.instanceId + accountKey;
  // What the last reset did stays readable once none is left.
  const [offered, setOffered] = useState<string>();
  if (account && resets > 0 && offered !== account) setOffered(account);
  if (!usage) return null;
  const limitResets = accountKey && offered === account ? <LimitResets key={account} e={e} accountKey={accountKey} now={now} /> : null;
  const checkedAt = validIsoTime(usage.checkedAt);

  if (usage.status === "unavailable") {
    return (
      <Section title={tr("providers.usage.title")}>
        <Row label={tr("providers.usage.limits")}>
          <span style={text(13, MUTED)}>{tr("providers.usage.unavailable")}</span>
        </Row>
        {limitResets}
        {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
      </Section>
    );
  }

  const windows = Array.isArray(usage.windows) ? shownQuotaWindows(e.driver, usage.windows) : [];
  const credits = accountCredits(e);
  if (windows.length === 0 && credits === null && resets === 0 && !limitResets) return null;
  const isStale = usage.status === "stale";

  return (
    <Section title={tr("providers.usage.title")}>
      {windows.map((w) => (
        <Row key={w.id} label={localizeUsageWindowLabel(w.label, locale)}><UsageWindowBar window={w} now={now} stale={isStale} /></Row>
      ))}
      {credits ? <div data-account-credit="extra">{tr("providers.account.extraCredits", { amount: credits.unlimited ? tr("providers.account.creditsUnlimited") : credits.balance ?? tr("providers.account.creditsAvailable") })}</div> : null}
      {limitResets ? limitResets
        : resets > 0 ? <div data-account-credit="reset">{tr("providers.account.resetCredits", { count: resets })}</div> : null}
      {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
    </Section>
  );
}
