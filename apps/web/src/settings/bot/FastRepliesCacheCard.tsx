// Settings > Bots > Advanced (B-13): opt-in same-instance fast replies and 1-hour cache care.
// Each subsection replaces only its own BotProfile field through update_bot. The whole card stays
// absent until host_status.botTurnEconomy proves that the host keeps those fields.
import { useId, useState, type KeyboardEvent, type ReactNode } from "react";
import type { BotCachePolicyConfig, BotFastRoutingConfig, BotProfile } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { useWebT } from "../../i18n/index.ts";
import { useProviderEntries } from "../../providers/context.tsx";
import { Button, INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { useRemoteBots } from "./RemoteBotsScope.tsx";
import { BotCard, InlineError, useCardCommand } from "./ui.tsx";

const CACHE_WINDOWS = [
  { minutes: 0, key: "settings.bot.economy.cache.off" },
  { minutes: 180, key: "settings.bot.economy.cache.3h" },
  { minutes: 360, key: "settings.bot.economy.cache.6h" },
  { minutes: 720, key: "settings.bot.economy.cache.12h" },
  { minutes: 1440, key: "settings.bot.economy.cache.24h" },
] as const;

type CacheWindow = (typeof CACHE_WINDOWS)[number]["minutes"];

function savedFastRouting(bot: BotProfile): BotFastRoutingConfig {
  return {
    enabled: bot.fastRouting?.enabled === true,
    allowEffortDowngrade: bot.fastRouting?.allowEffortDowngrade === true,
    ...(bot.fastRouting?.fastModel ? { fastModel: bot.fastRouting.fastModel } : {}),
  };
}

function savedCachePolicy(bot: BotProfile): BotCachePolicyConfig {
  return {
    expiryCompactionEnabled: bot.cachePolicy?.expiryCompactionEnabled === true,
    ...(bot.cachePolicy?.keepwarmWindowMinutes !== undefined
      ? { keepwarmWindowMinutes: bot.cachePolicy.keepwarmWindowMinutes }
      : {}),
  };
}

function sameFast(a: BotFastRoutingConfig, b: BotFastRoutingConfig): boolean {
  return a.enabled === b.enabled
    && (a.fastModel ?? null) === (b.fastModel ?? null)
    && (a.allowEffortDowngrade === true) === (b.allowEffortDowngrade === true);
}

function sameCache(a: BotCachePolicyConfig, b: BotCachePolicyConfig): boolean {
  return (a.keepwarmWindowMinutes ?? null) === (b.keepwarmWindowMinutes ?? null)
    && (a.expiryCompactionEnabled === true) === (b.expiryCompactionEnabled === true);
}

function fastModel(config: BotFastRoutingConfig, model: string): BotFastRoutingConfig {
  const { fastModel: _previous, ...rest } = config;
  return model ? { ...rest, fastModel: model } : rest;
}

function cacheWindow(config: BotCachePolicyConfig, minutes: CacheWindow): BotCachePolicyConfig {
  const { keepwarmWindowMinutes: _previous, ...rest } = config;
  return minutes === 0 ? rest : { ...rest, keepwarmWindowMinutes: minutes };
}

export function FastRepliesCacheCard({ bot, editable }: { bot: BotProfile; editable: boolean }): ReactNode {
  const t = useWebT();
  const ids = useId();
  const client = useClient();
  // Another machine's bot: this host's capabilities say nothing about that machine's host, so the
  // card neither reads them nor shows until that machine's own support can be read.
  const remote = useRemoteBots() !== null;
  const capabilityClient = remote ? null : client;
  const supported = useHostCapability(capabilityClient, "botTurnEconomy");
  // The cache section needs an engine that serves the cache requests (B-13 Part B).
  const cacheSupported = useHostCapability(capabilityClient, "botCacheKeepwarm") === true;
  const entries = useProviderEntries();
  const fastCmd = useCardCommand(bot.botId + ":fast-routing");
  const cacheCmd = useCardCommand(bot.botId + ":cache-policy");
  const savedFast = savedFastRouting(bot);
  const savedCache = savedCachePolicy(bot);
  const [fastDraft, setFastDraft] = useState<BotFastRoutingConfig | null>(null);
  const [cacheDraft, setCacheDraft] = useState<BotCachePolicyConfig | null>(null);
  const fast = fastDraft ?? savedFast;
  const cache = cacheDraft ?? savedCache;
  const fastDirty = fastDraft !== null && !sameFast(fast, savedFast);
  const cacheDirty = cacheDraft !== null && !sameCache(cache, savedCache);
  const provider = entries?.find((entry) => entry.instanceId === bot.defaultModelSelection.instanceId) ?? null;
  // Same-instance siblings only; the bot's own model is never its fast model.
  const models = (provider?.probe.models ?? []).filter((model) => model.slug !== bot.defaultModelSelection.model);
  const providerName = provider?.displayName?.trim() || bot.defaultModelSelection.instanceId;

  if (supported !== true || remote) return null;

  const changeFast = (next: BotFastRoutingConfig) => {
    setFastDraft(next);
    fastCmd.setError(null);
  };
  const changeCache = (next: BotCachePolicyConfig) => {
    setCacheDraft(next);
    cacheCmd.setError(null);
  };
  const saveFast = async () => {
    if (!fastDirty || !fastDraft || !editable || fastCmd.busy || supported !== true) return;
    const result = await fastCmd.run({ type: "update_bot", botId: bot.botId, fastRouting: fastDraft });
    if (result?.ok) setFastDraft(null);
  };
  const saveCache = async () => {
    if (!cacheDirty || !cacheDraft || !editable || cacheCmd.busy || supported !== true) return;
    const result = await cacheCmd.run({ type: "update_bot", botId: bot.botId, cachePolicy: cacheDraft });
    if (result?.ok) setCacheDraft(null);
  };
  const fastSummary = t(fast.enabled ? "settings.bot.economy.summary.fastOn" : "settings.bot.economy.summary.fastOff");
  const cacheSummary = cache.keepwarmWindowMinutes === undefined
    ? t("settings.bot.economy.summary.cacheOff")
    : CACHE_WINDOWS.some((option) => option.minutes === cache.keepwarmWindowMinutes)
      ? t("settings.bot.economy.summary.cacheHours", { hours: cache.keepwarmWindowMinutes / 60 })
      : t("settings.bot.economy.summary.cacheMinutes", { minutes: cache.keepwarmWindowMinutes });

  return (
    <BotCard title={t("settings.bot.economy.title")} data="fast-replies-cache">
      <details data-economy-details="" className="rounded-lg">
        <summary className="cursor-pointer rounded-md py-1 outline-none focus-visible:ring-2 focus-visible:ring-ring">
          <span style={text(13, INK, 500)}>{t("settings.bot.economy.summaryTitle")}</span>{" "}
          <span style={text(12, MUTED)}>{cacheSupported ? fastSummary + " · " + cacheSummary : fastSummary}</span>
        </summary>
        <div className="mt-4 flex flex-col gap-4">
          <section aria-labelledby={ids + "fast-title"} data-economy-section="fast" className="flex flex-col gap-3 rounded-xl bg-(--surface-code-well) p-3">
            <SettingRow
              id={ids + "fast-title"}
              title={t("settings.bot.economy.fast.title")}
              description={t("settings.bot.economy.fast.description")}
              control={<Toggle on={fast.enabled} disabled={!editable || fastCmd.busy} label={t("settings.bot.economy.fast.title")} onChange={(enabled) => changeFast({ ...fast, enabled })} />}
            />
            {fast.enabled ? (
              <>
                <div className="flex flex-col gap-1">
                  <label htmlFor={ids + "fast-model"} style={text(12, MUTED, 500)}>{t("settings.bot.economy.fast.model")}</label>
                  <select
                    id={ids + "fast-model"}
                    aria-label={t("settings.bot.economy.fast.model")}
                    className="goat2-select h-9 w-full rounded-lg border border-(--border-strong) bg-(--surface-well) px-2.5 text-sm text-(--fg-primary) outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    value={fast.fastModel ?? ""}
                    disabled={!editable || fastCmd.busy}
                    onChange={(event) => changeFast(fastModel(fast, event.target.value))}
                  >
                    <option value="">{t("settings.bot.economy.fast.automatic")}</option>
                    {models.map((model) => <option key={model.slug} value={model.slug}>{model.name?.trim() || model.slug}</option>)}
                  </select>
                  <span style={text(12, MUTED)}>{t("settings.bot.economy.fast.modelDescription", { provider: providerName })}</span>
                </div>
                <SettingRow
                  title={t("settings.bot.economy.fast.allowEffort")}
                  description={t("settings.bot.economy.fast.allowEffortDescription")}
                  control={<Toggle on={fast.allowEffortDowngrade === true} disabled={!editable || fastCmd.busy} label={t("settings.bot.economy.fast.allowEffort")} onChange={(allowEffortDowngrade) => changeFast({ ...fast, allowEffortDowngrade })} />}
                />
              </>
            ) : null}
            <SectionFooter
              error={fastCmd.error}
              dirty={fastDirty}
              busy={fastCmd.busy}
              disabled={!editable}
              onDiscard={() => { setFastDraft(null); fastCmd.setError(null); }}
              onSave={() => void saveFast()}
            />
          </section>

          {cacheSupported ? <section aria-labelledby={ids + "cache-title"} data-economy-section="cache" className="flex flex-col gap-3 rounded-xl bg-(--surface-code-well) p-3">
            <h3 id={ids + "cache-title"} className="m-0" style={text(13, INK, 600)}>{t("settings.bot.economy.cache.title")}</h3>
            <div className="flex flex-col gap-2">
              <div className="flex flex-col gap-1">
                <span style={text(13, INK, 500)}>{t("settings.bot.economy.cache.window")}</span>
                <span style={text(12, MUTED)}>{t("settings.bot.economy.cache.windowDescription")}</span>
              </div>
              <CacheWindowPicker
                value={cache.keepwarmWindowMinutes}
                disabled={!editable || cacheCmd.busy}
                label={t("settings.bot.economy.cache.window")}
                onChange={(minutes) => changeCache(cacheWindow(cache, minutes))}
              />
            </div>
            <SettingRow
              title={t("settings.bot.economy.cache.compact")}
              description={t("settings.bot.economy.cache.compactDescription")}
              control={<Toggle on={cache.expiryCompactionEnabled === true} disabled={!editable || cacheCmd.busy} label={t("settings.bot.economy.cache.compact")} onChange={(expiryCompactionEnabled) => changeCache({ ...cache, expiryCompactionEnabled })} />}
            />
            <SectionFooter
              error={cacheCmd.error}
              dirty={cacheDirty}
              busy={cacheCmd.busy}
              disabled={!editable}
              onDiscard={() => { setCacheDraft(null); cacheCmd.setError(null); }}
              onSave={() => void saveCache()}
            />
          </section> : null}
        </div>
      </details>
    </BotCard>
  );
}

function SettingRow({ id, title, description, control }: { id?: string; title: string; description: string; control: ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-4">
      <div className="flex min-w-0 flex-col gap-1">
        <h3 id={id} className="m-0" style={text(13, INK, 600)}>{title}</h3>
        <span style={text(12, MUTED)}>{description}</span>
      </div>
      {control}
    </div>
  );
}

function SectionFooter({ error, dirty, busy, disabled, onDiscard, onSave }: {
  error: string | null; dirty: boolean; busy: boolean; disabled: boolean; onDiscard: () => void; onSave: () => void;
}) {
  const t = useWebT();
  return (
    <div className="flex flex-wrap items-center justify-end gap-2">
      {error ? <InlineError>{error}</InlineError> : null}
      <Button onClick={onDiscard} disabled={!dirty || busy}>{t("settings.bot.discard")}</Button>
      <Button primary onClick={onSave} disabled={!dirty || busy || disabled}>{busy ? t("settings.bot.saving") : t("settings.bot.save")}</Button>
    </div>
  );
}

function CacheWindowPicker({ value, disabled, label, onChange }: {
  value: number | undefined; disabled: boolean; label: string; onChange: (minutes: CacheWindow) => void;
}) {
  const t = useWebT();
  const selected = value ?? 0;
  const activeIndex = CACHE_WINDOWS.findIndex((option) => option.minutes === selected);
  const select = (index: number) => {
    const option = CACHE_WINDOWS[Math.max(0, Math.min(CACHE_WINDOWS.length - 1, index))];
    if (option) onChange(option.minutes);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    const current = activeIndex < 0 ? 0 : activeIndex;
    let next: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") next = current + 1;
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = current - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = CACHE_WINDOWS.length - 1;
    if (next === null) return;
    event.preventDefault();
    const clamped = Math.max(0, Math.min(CACHE_WINDOWS.length - 1, next));
    select(clamped);
    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')[clamped]?.focus();
  };
  return (
    <div role="radiogroup" aria-label={label} data-effort-segmented="" data-cache-window-picker="" onKeyDown={onKeyDown}
      className="flex w-full items-center gap-0.5 rounded-lg bg-(--surface-bevel-outer) p-0.5">
      {CACHE_WINDOWS.map((option, index) => {
        const active = option.minutes === selected;
        return (
          <button
            key={option.minutes}
            type="button"
            role="radio"
            aria-checked={active}
            disabled={disabled}
            tabIndex={index === (activeIndex < 0 ? 0 : activeIndex) ? 0 : -1}
            onClick={() => onChange(option.minutes)}
            className={active
              ? "min-w-0 flex-1 cursor-pointer rounded-md bg-(--surface-row-active) px-2 py-1 text-center text-xs font-semibold text-(--fg-primary) shadow-xs outline-none ring-1 ring-(--border-bevel-inner) ring-inset focus-visible:ring-2 focus-visible:ring-ring"
              : "min-w-0 flex-1 cursor-pointer rounded-md px-2 py-1 text-center text-xs font-medium text-(--fg-muted) outline-none transition-[background-color,color] duration-90 hover:bg-(--surface-row-hover) hover:text-(--fg-primary) hover:duration-0 focus-visible:ring-2 focus-visible:ring-ring"}
          >
            {t(option.key)}
          </button>
        );
      })}
    </div>
  );
}
