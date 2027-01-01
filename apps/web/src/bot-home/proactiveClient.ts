// Everything apps/web shares about the Proactive Bot: the typed command runner, formatting helpers, and the one path
// every control (briefing card, inspector, settings card) saves HostSettings.proactiveBot through.
import { useState, useSyncExternalStore } from "react";
import type {
  ProactiveAction,
  ProactiveActionResult,
  ProactiveAuditEntry,
  ProactiveAuditOutcome,
  ProactiveBotSettings,
  ProactiveSourceKind,
  HostSettings,
} from "@goat2/contracts-rs";
import { buildProactiveActionFrame, computeProactiveSnoozeUntilMs, DEFAULT_PROACTIVE_BOT_SETTINGS, newId } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { confirmSuccess } from "../popup/successFeedback";
import { useClient, useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { useWebT, webT, type WebLocale } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import "./proactive.css";

export interface ProactiveActionAnswer {
  readonly ok: boolean;
  readonly result?: ProactiveActionResult;
  readonly errorMessage?: string;
}

export async function runProactiveAction(
  client: Pick<HostClient, "command">,
  action: ProactiveAction,
): Promise<ProactiveActionAnswer> {
  const clientRequestId = newId();
  const frame = buildProactiveActionFrame(newId(), clientRequestId, action);
  const res = await client.command(
    { type: frame.type, action: frame.action },
    frame.clientRequestId,
  );
  if (!res.ok) {
    return {
      ok: false,
      ...(res.error?.message ? { errorMessage: localizeHostError(res.error.message) } : {}),
    };
  }
  return {
    ok: true,
    ...(res.value?.proactive ? { result: res.value.proactive } : {}),
  };
}

export function normalizeProactiveSettings(
  settings: ProactiveBotSettings | undefined | null,
): ProactiveBotSettings {
  if (!settings) return DEFAULT_PROACTIVE_BOT_SETTINGS;
  return {
    ...DEFAULT_PROACTIVE_BOT_SETTINGS,
    ...settings,
    sources: {
      ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources,
      ...settings.sources,
    },
  };
}

export function proactiveSourceLabelKey(
  kind: ProactiveSourceKind,
):
  | "botHome.proactive.source.github"
  | "botHome.proactive.source.threads"
  | "botHome.proactive.source.slack"
  | "botHome.proactive.source.discord" {
  switch (kind) {
    case "github":
      return "botHome.proactive.source.github";
    case "threads":
      return "botHome.proactive.source.threads";
    case "slack":
      return "botHome.proactive.source.slack";
    case "discord":
      return "botHome.proactive.source.discord";
  }
}

export function proactiveOutcomeLabelKey(
  outcome: ProactiveAuditOutcome,
):
  | "settings.bot.proactive.outcome.surfaced"
  | "settings.bot.proactive.outcome.nothingToDo"
  | "settings.bot.proactive.outcome.deferredQuietHours"
  | "settings.bot.proactive.outcome.paused"
  | "settings.bot.proactive.outcome.budgetPaused"
  | "settings.bot.proactive.outcome.missedBeyondGrace"
  | "settings.bot.proactive.outcome.poolNotPrimary"
  | "settings.bot.proactive.outcome.conflictSkipped"
  | "settings.bot.proactive.outcome.error" {
  switch (outcome) {
    case "surfaced":
      return "settings.bot.proactive.outcome.surfaced";
    case "nothing_to_do":
      return "settings.bot.proactive.outcome.nothingToDo";
    case "deferred_quiet_hours":
      return "settings.bot.proactive.outcome.deferredQuietHours";
    case "paused":
      return "settings.bot.proactive.outcome.paused";
    case "budget_paused":
      return "settings.bot.proactive.outcome.budgetPaused";
    case "missed_beyond_grace":
      return "settings.bot.proactive.outcome.missedBeyondGrace";
    case "pool_not_primary":
      return "settings.bot.proactive.outcome.poolNotPrimary";
    case "conflict_skipped":
      return "settings.bot.proactive.outcome.conflictSkipped";
    case "error":
      return "settings.bot.proactive.outcome.error";
  }
}

/** The headline of an activity log row. A changed channel is no run, so it has its own. */
export function proactiveAuditLabelKey(entry: Pick<ProactiveAuditEntry, "outcome" | "sources">) {
  return entry.sources.includes("channel_change")
    ? ("settings.bot.proactive.outcome.channelsChanged" as const)
    : proactiveOutcomeLabelKey(entry.outcome);
}

export function formatProactiveTimestamp(ms: number, locale?: WebLocale, timestampFormat?: TimestampFormat): string {
  try {
    return uiDateTimeFormat({ hour: "2-digit", minute: "2-digit" }, locale, timestampFormat).format(ms);
  } catch {
    return "";
  }
}

export function formatProactiveDateTime(ms: number, locale?: WebLocale, timestampFormat?: TimestampFormat): string {
  try {
    return uiDateTimeFormat(
      { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" },
      locale,
      timestampFormat,
    ).format(ms);
  } catch {
    return "";
  }
}

export function parseCsvTokens(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,]+/u)) {
    const trimmed = part.trim();
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

type SettingsClient = Pick<HostClient, "watchSettings" | "updateSettings">;

export type ProactiveSettingsChange = (latest: ProactiveBotSettings) => ProactiveBotSettings;

export type ProactiveSettingsWrite =
  | { readonly ok: true; readonly previous: ProactiveBotSettings; readonly next: ProactiveBotSettings }
  | { readonly ok: false; readonly errorMessage?: string | undefined };

const SETTINGS_READ_TIMEOUT_MS = 8_000;

/** The last write, used until the settings feed moves past the value it was based on. */
const written = new WeakMap<SettingsClient, { readonly base: ProactiveBotSettings | undefined; readonly value: ProactiveBotSettings }>();
const queues = new WeakMap<SettingsClient, Promise<unknown>>();

function readHostSettings(client: SettingsClient): Promise<HostSettings> {
  return new Promise((resolve, reject) => {
    let stop: (() => void) | null = null;
    let settled = false;
    const finish = (settings: HostSettings | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      // The feed may answer before watchSettings returns its release.
      queueMicrotask(() => stop?.());
      if (settings) resolve(settings);
      else reject(new Error(""));
    };
    const timer = setTimeout(() => finish(null), SETTINGS_READ_TIMEOUT_MS);
    stop = client.watchSettings((settings) => {
      if (settings) finish(settings);
    });
  });
}

/** Applies the change to the latest proactive settings and saves them. Writes from one client run one at a time. */
export function updateProactiveSettings(client: SettingsClient, change: ProactiveSettingsChange): Promise<ProactiveSettingsWrite> {
  const write = async (): Promise<ProactiveSettingsWrite> => {
    try {
      const base = (await readHostSettings(client)).proactiveBot;
      const pending = written.get(client);
      const previous = normalizeProactiveSettings(pending && pending.base === base ? pending.value : base);
      const next = change(previous);
      const res = await client.updateSettings({ proactiveBot: next });
      if (!res.ok) return { ok: false, errorMessage: res.error?.message ? localizeHostError(res.error.message) : undefined };
      written.set(client, { base, value: next });
      return { ok: true, previous, next };
    } catch (err: unknown) {
      return { ok: false, errorMessage: err instanceof Error && err.message ? localizeHostError(err.message) : undefined };
    }
  };
  const queued = (queues.get(client) ?? Promise.resolve()).then(write);
  queues.set(client, queued);
  return queued;
}

interface ProactiveSettingsStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly get: () => ProactiveBotSettings | null;
}

const stores = new WeakMap<SettingsClient, ProactiveSettingsStore>();

/** One snapshot per client, kept the same object until the host sends a different one. */
function settingsStore(client: SettingsClient): ProactiveSettingsStore {
  let store = stores.get(client);
  if (store) return store;
  let raw: ProactiveBotSettings | undefined;
  let value: ProactiveBotSettings | null = null;
  store = {
    subscribe: (notify) =>
      client.watchSettings((next) => {
        if (!next) return;
        if (value === null || next.proactiveBot !== raw) {
          raw = next.proactiveBot;
          value = normalizeProactiveSettings(raw);
        }
        // Every subscriber hears about it, also the ones that run after the snapshot is already current.
        notify();
      }),
    get: () => value,
  };
  stores.set(client, store);
  return store;
}

/** The host's proactive settings, or null until the settings feed has answered. */
export function useProactiveSettings(): ProactiveBotSettings | null {
  const store = settingsStore(useClient());
  return useSyncExternalStore(store.subscribe, store.get);
}

export const PROACTIVE_SETTINGS_ANCHOR = "proactive-briefings";

const UNDO_TOAST_MS = 10_000;

export function useProactiveControls() {
  const tr = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const navigate = useNavigate();
  const mainBotId = useHostSelector(
    (s) => Object.values(s.state.bots).find((bot) => bot.role === "main" && !bot.archivedAt)?.botId,
    Object.is,
  );
  const settings = useProactiveSettings();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async (change: ProactiveSettingsChange) => {
    setBusy(true);
    setError(null);
    const res = await updateProactiveSettings(client, change);
    setBusy(false);
    if (!res.ok) setError(res.errorMessage ?? tr("botHome.proactive.saveFailed"));
    return res;
  };

  const pause4h = async (status?: HTMLElement | null) => {
    const until = computeProactiveSnoozeUntilMs(now().getTime(), "4h");
    const res = await save((latest) => ({ ...latest, paused: false, pausedUntilMs: until }));
    if (res.ok) {
      confirmSuccess(
        webT("botHome.proactive.pausedToast", { time: formatProactiveTimestamp(until) }),
        status ? () => status.querySelector(`[data-proactive-inspector-status="${until}"]`) : undefined,
      );
    }
  };

  const resume = async () => {
    await save(({ pausedUntilMs: _until, ...latest }) => ({ ...latest, paused: false }));
  };

  const turnOff = async () => {
    const res = await save((latest) => ({ ...latest, enabled: false }));
    if (!res.ok) return;
    const wasEnabled = res.previous.enabled;
    // The clicked control may be gone by the time Undo is pressed, so this write reports through its own toast.
    const toastId = toastManager.add({
      type: "success",
      title: webT("botHome.proactive.turnedOffToast"),
      timeout: UNDO_TOAST_MS,
      actionProps: {
        children: webT("botHome.proactive.undo"),
        onClick: () => {
          toastManager.close(toastId);
          void updateProactiveSettings(client, (latest) => ({ ...latest, enabled: wasEnabled })).then((undone) => {
            if (!undone.ok) {
              toastManager.add({ type: "error", title: undone.errorMessage ?? webT("botHome.proactive.saveFailed") });
            }
          });
        },
      },
    });
  };

  const openSettings = () => {
    // An empty scopeMachine names this machine, where these settings live, whatever Settings showed last.
    void navigate({
      to: "/settings/bots-channels",
      search: { scopeMachine: "", ...(mainBotId ? { botId: mainBotId } : {}) },
      hash: PROACTIVE_SETTINGS_ANCHOR,
    });
  };

  const enabled = settings?.enabled ?? true;
  const pausedIndefinitely = settings?.paused === true;

  return { settings, enabled, pausedIndefinitely, busy, error, pause4h, resume, turnOff, openSettings };
}
