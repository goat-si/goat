// Status-bar usage popover (Spec L4-P2-04): displays EVERY limit window of EVERY saved account
// across all providers with progressive probing status, Recessed Precision Light/Dark parity,
// zero React effect hooks, and strict >=12px typography.
import { useRef, useState } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon";
import { AnchoredPopup } from "../popup/AnchoredPopup.tsx";
import { useDefaultAccounts } from "../providers/accountView.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { localizeUsageWindowLabel } from "../usageWindowLabel.ts";
import { formatLocalizedResetIn } from "../components/chat/ThreadDetailsTelemetry.tsx";
import { asV1DriverKind } from "./usageData.ts";
import {
  buildStatusBarUsageModel,
  type StatusBarUsageAccount,
  type StatusBarUsageModel,
  type UsageWindowTone,
} from "./statusBarUsageModel.ts";
import "./statusBarUsagePopover.css";

const POPOVER_PLACEMENT = { side: "bottom", align: "end", gap: 6 } as const;

function ringStrokeColor(tone: UsageWindowTone): string {
  if (tone === "danger") return "var(--signal-danger)";
  if (tone === "warning") return "var(--signal-warning)";
  return "var(--fg-primary)";
}

function StatusMicroRing({
  percent,
  tone,
}: {
  readonly percent: number;
  readonly tone: UsageWindowTone;
}) {
  const size = 14;
  const strokeWidth = 1.75;
  const radius = (size - strokeWidth) / 2;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - Math.max(0, Math.min(100, percent)) / 100);
  return (
    <svg
      width={size}
      height={size}
      viewBox={`0 0 ${size} ${size}`}
      aria-hidden="true"
      style={{ flexShrink: 0, transform: "rotate(-90deg)" }}
    >
      <circle
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        stroke="var(--border-subtle)"
        strokeWidth={strokeWidth}
      />
      <circle
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        stroke={ringStrokeColor(tone)}
        strokeWidth={strokeWidth}
        strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={dashOffset}
      />
    </svg>
  );
}

function AccountWindowBlock({
  account,
  showDefaultTag,
  now,
}: {
  readonly account: StatusBarUsageAccount;
  readonly showDefaultTag: boolean;
  readonly now: number;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const cooldownLabel = account.cooldownUntil
    ? formatLocalizedResetIn(account.cooldownUntil, now, locale, t)
    : null;

  const metaParts: string[] = [];
  if (account.probing) {
    metaParts.push(t("usage.remaining.checkingQuota"));
  } else if (account.stale) {
    metaParts.push(t("usage.remaining.noCurrentReading"));
  } else {
    if (showDefaultTag && account.isDefault) {
      metaParts.push(t("usage.statusPopover.defaultAccount"));
    }
    if (cooldownLabel) {
      metaParts.push(cooldownLabel);
    }
  }

  return (
    <div data-status-bar-usage-account={account.instanceId}>
      <div data-status-bar-usage-account-head="">
        <span data-status-bar-usage-account-name="">{account.accountName}</span>
        <span data-status-bar-usage-account-meta="">{metaParts.join(" · ")}</span>
      </div>

      {account.windows.length === 0 ? (
        <span data-status-bar-usage-reset="">
          {account.probing
            ? t("usage.remaining.checkingQuota")
            : account.unavailable
              ? t("usage.remaining.unavailableDetail")
              : t("usage.remaining.noReadingMessage")}
        </span>
      ) : (
        account.windows.map((window) => {
          const resetText = formatLocalizedResetIn(window.resetsAt, now, locale, t);
          return (
            <div key={window.id} data-status-bar-usage-window={window.id}>
              <div data-status-bar-usage-window-row="">
                <span data-status-bar-usage-window-label="">
                  {localizeUsageWindowLabel(window.label, locale)}
                </span>
                <span data-status-bar-usage-window-pct="" data-tone={window.tone}>
                  {t("usage.statusPopover.percentLeft", { percent: window.remainingPercent })}
                </span>
              </div>
              <div
                role="progressbar"
                aria-label={localizeUsageWindowLabel(window.label, locale)}
                aria-valuenow={window.remainingPercent}
                aria-valuemin={0}
                aria-valuemax={100}
                data-status-bar-usage-meter=""
              >
                <span
                  data-status-bar-usage-meter-fill=""
                  data-tone={window.tone}
                  style={{ width: `${window.remainingPercent}%` }}
                />
              </div>
              {resetText ? <span data-status-bar-usage-reset="">{resetText}</span> : null}
            </div>
          );
        })
      )}
    </div>
  );
}

/**
 * Reusable inner content listing every saved account and every limit window across providers.
 * Used both by the standalone status-bar popover and the thread telemetry quota popover.
 */
export function StatusBarUsageAccountsList({
  model,
  now,
}: {
  readonly model: StatusBarUsageModel;
  readonly now: number;
}) {
  const t = useWebT();

  if (model.groups.length === 0) {
    return (
      <div role="status" data-status-bar-usage-empty="">
        {t("usage.statusPopover.empty")}
      </div>
    );
  }

  return (
    <>
      {model.probingCount > 0 ? (
        <div role="status" data-status-bar-usage-probing-banner="">
          <span>{t("usage.statusPopover.checkingCount", { count: model.probingCount })}</span>
        </div>
      ) : null}
      {model.groups.map((group) => (
        <section key={group.accounts[0]?.instanceId ?? group.driver} data-status-bar-usage-group={group.driver}>
          <div data-status-bar-usage-group-head="">
            <span data-status-bar-usage-group-name="">
              <ProviderInstanceIcon
                driverKind={asV1DriverKind(group.driver)}
                displayName={group.providerLabel}
                indicatorBackground="var(--surface-popover)"
                className="size-4 shrink-0"
                iconClassName="size-3.5 text-foreground/85"
              />
              <span>{group.providerLabel}</span>
            </span>
            {group.autoSwitchOptedOut ? (
              <span data-status-bar-usage-optout-tag="">
                {t("usage.statusPopover.autoSwitchOff")}
              </span>
            ) : null}
          </div>
          {group.accounts.map((account) => (
            <AccountWindowBlock
              key={account.instanceId}
              account={account}
              showDefaultTag={group.accounts.length > 1}
              now={now}
            />
          ))}
        </section>
      ))}
    </>
  );
}

export function StatusBarUsagePopover({
  entries,
  now,
  refreshing = false,
  onRefresh,
  defaultOpen = false,
}: {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly now: number;
  readonly refreshing?: boolean;
  readonly onRefresh?: () => void;
  readonly defaultOpen?: boolean;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(defaultOpen);
  const anchor = useRef<HTMLSpanElement | null>(null);
  const driverDefaultAccounts = useDefaultAccounts().accounts?.defaults ?? null;
  const model = buildStatusBarUsageModel(entries, now, driverDefaultAccounts);

  const triggerLabel =
    model.tightestPercent !== null
      ? t("usage.statusPopover.triggerSummary", {
          percent: model.tightestPercent,
          accounts: model.totalAccounts,
        })
      : t("usage.statusPopover.title");

  return (
    <span
      ref={anchor}
      data-status-bar-usage=""
      style={{ display: "inline-flex", position: "relative" }}
      onKeyDown={(event) => {
        if (open && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
        }
      }}
    >
      <button
        type="button"
        data-status-bar-usage-trigger=""
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={triggerLabel}
        onClick={() => setOpen((prev) => !prev)}
      >
        <StatusMicroRing
          percent={model.tightestPercent ?? 100}
          tone={model.tightestTone}
        />
        <span>
          {model.tightestPercent !== null
            ? `${model.tightestPercent}%`
            : t("usage.statusPopover.title")}
        </span>
        {model.totalAccounts > 1 ? (
          <span data-status-bar-usage-account-meta="">
            {t("usage.statusPopover.accountsBadge", { count: model.totalAccounts })}
          </span>
        ) : null}
      </button>

      {open ? (
        <>
          <div
            aria-hidden="true"
            data-status-bar-usage-backdrop=""
            onClick={() => setOpen(false)}
          />
          <AnchoredPopup anchor={anchor} placement={POPOVER_PLACEMENT} zIndex={50}>
            <div
              role="dialog"
              aria-label={t("usage.statusPopover.title")}
              data-status-bar-usage-popover=""
            >
              <div data-status-bar-usage-header="">
                <span data-status-bar-usage-title="">{t("usage.statusPopover.title")}</span>
                <div data-status-bar-usage-actions="">
                  {onRefresh ? (
                    <button
                      type="button"
                      data-status-bar-usage-action="refresh"
                      disabled={refreshing}
                      onClick={onRefresh}
                    >
                      {t("settings.deviceSettings.refresh")}
                    </button>
                  ) : null}
                  <button
                    type="button"
                    data-status-bar-usage-action="close"
                    onClick={() => setOpen(false)}
                  >
                    {t("usage.statusPopover.close")}
                  </button>
                </div>
              </div>
              <StatusBarUsageAccountsList model={model} now={now} />
            </div>
          </AnchoredPopup>
        </>
      ) : null}
    </span>
  );
}
