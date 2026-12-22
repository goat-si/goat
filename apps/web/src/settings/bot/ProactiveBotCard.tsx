// Proactive Bot Activity Memory & Briefings settings card for the main bot.
// Mounted inside BotsChannelsSettingsPage's 720px single-column stack (zero nested subcards,
// pure monochrome ink primaries, write-only Discord passive token handling).
import { useEffect, useId, useState, type ReactNode } from "react";
import type {
  ProactiveAuditEntry,
  ProactiveBotSettings,
  ProactiveLevel,
  ProactiveSourceKind,
  ProactiveStatusSnapshot,
  QuietHoursSettings,
} from "@goat2/contracts-rs";
import { computeProactiveSnoozeUntilMs, DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import { useClient, useHostContext, useHostSelector } from "../../host/HostProvider.tsx";
import { useWebT } from "../../i18n/index.ts";
import { Button, Toggle } from "../../providers/ui.tsx";
import {
  formatProactiveDateTime,
  normalizeProactiveSettings,
  parseCsvTokens,
  proactiveOutcomeLabelKey,
  runProactiveAction,
  PROACTIVE_SETTINGS_ANCHOR,
  updateProactiveSettings,
  type ProactiveSettingsChange,
} from "../../bot-home/proactiveClient.ts";
import { ProactiveStatusHeader } from "./ProactiveStatusHeader.tsx";
import { BotCard, InlineError } from "./ui.tsx";

export interface ProactiveBotCardProps {
  readonly editable: boolean;
}

const LEVELS: readonly ProactiveLevel[] = ["off", "briefings_only", "balanced", "proactive"];
const WEEKDAYS: readonly number[] = [1, 2, 3, 4, 5, 6, 0];

const rowDividerStyle = {
  borderTop: "1px solid var(--border-subtle)",
  display: "flex",
  flexDirection: "column",
  gap: 10,
  paddingTop: 12,
} as const;

const compactInputStyle = {
  backgroundColor: "var(--surface-well)",
  border: "1px solid var(--border-bevel-inner)",
  borderRadius: 8,
  boxSizing: "border-box",
  color: "var(--fg-primary)",
  fontFamily: "var(--font-sans)",
  fontSize: 13,
  height: 32,
  lineHeight: "18px",
  padding: "0 10px",
} as const;

export function ProactiveBotCard({ editable }: ProactiveBotCardProps): ReactNode {
  const tr = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const ids = useId();
  const connection = useHostSelector((s) => s.connection, Object.is);
  const liveStatus = useHostSelector((s) => s.state.proactiveStatus, Object.is);

  const [settings, setSettings] = useState<ProactiveBotSettings>(DEFAULT_PROACTIVE_BOT_SETTINGS);
  // Controls stay disabled until the host's own settings arrive, so the card never offers to change a guess.
  const [loaded, setLoaded] = useState(false);
  const [quietHours, setQuietHours] = useState<QuietHoursSettings | undefined>(undefined);
  const [status, setStatus] = useState<ProactiveStatusSnapshot | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [timezoneDraft, setTimezoneDraft] = useState("");
  const [cooldownDraft, setCooldownDraft] = useState("30");
  const [slackChannelsDraft, setSlackChannelsDraft] = useState("");
  const [discordChannelsDraft, setDiscordChannelsDraft] = useState("");
  const [discordTokenDraft, setDiscordTokenDraft] = useState("");
  const [tokenBusy, setTokenBusy] = useState(false);
  const [tokenMessage, setTokenMessage] = useState<string | null>(null);

  const [runBusy, setRunBusy] = useState(false);
  const [runMessage, setRunMessage] = useState<string | null>(null);

  const [auditOpen, setAuditOpen] = useState(false);
  const [auditLoading, setAuditLoading] = useState(false);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [auditEntries, setAuditEntries] = useState<readonly ProactiveAuditEntry[]>([]);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribe to host settings so ProactiveBotCard stays synced with persisted proactiveBot settings.
  useEffect(() => {
    const stop = client.watchSettings((next) => {
      if (!next) return;
      const normalized = normalizeProactiveSettings(next.proactiveBot);
      setSettings(normalized);
      setLoaded(true);
      setQuietHours(next.notifications?.quietHours);
      setTimezoneDraft(normalized.timezone ?? "");
      setCooldownDraft(String(normalized.nudgeCooldownMinutes));
      setSlackChannelsDraft(normalized.sources.slackChannelIds.join(", "));
      setDiscordChannelsDraft(normalized.sources.discordChannelIds.join(", "));
    });
    return stop;
  }, [client]);

  // The newest answer wins, whether it came from the live cards feed or from a command.
  const [seenLive, setSeenLive] = useState(liveStatus);
  if (liveStatus !== seenLive) {
    setSeenLive(liveStatus);
    if (liveStatus) setStatus(liveStatus);
  }
  // Pausing, turning off and rescheduling move the next briefing, so those settings read the status again.
  const scheduleKey = JSON.stringify([
    settings.enabled,
    settings.paused,
    settings.pausedUntilMs,
    settings.proactivityLevel,
    settings.morningBriefingEnabled,
    settings.morningBriefingTime,
    settings.morningBriefingWeekdays,
    settings.timezone,
  ]);

  // oxlint-disable-next-line goat/react-effect-budget -- Load the ProactiveStatusSnapshot (including write-only Discord token configured state) on open connection and after schedule changes.
  useEffect(() => {
    if (connection !== "open") return;
    let active = true;
    void runProactiveAction(client, { action: "get_status" }).then(
      (res) => {
        if (!active || !res.ok || !res.result?.status) return;
        setStatus(res.result.status);
      },
      () => undefined,
    );
    return () => {
      active = false;
    };
  }, [client, connection, scheduleKey]);

  const effectiveStatus = status ?? liveStatus ?? null;
  const locked = !editable || saving || !loaded;
  // Off means off: everything under the master switch is disabled, not only dimmed.
  const disabled = locked || !settings.enabled;
  // Native fields keep their full ink when disabled, so they are dimmed like the buttons beside them.
  const inputStyle = { ...compactInputStyle, opacity: disabled ? 0.5 : 1 };
  const nowMs = now().getTime();
  const isPausedUntil =
    settings.pausedUntilMs !== undefined && settings.pausedUntilMs > nowMs;
  const isPaused = settings.paused || isPausedUntil;

  const commitSettings = async (change: ProactiveSettingsChange) => {
    if (locked) return;
    setSaving(true);
    setError(null);
    const previous = settings;
    setSettings(change(previous));
    const res = await updateProactiveSettings(client, change);
    setSaving(false);
    if (!res.ok) {
      setSettings(previous);
      setError(res.errorMessage ?? tr("botHome.proactive.saveFailed"));
    }
  };

  const levelLabel = (level: ProactiveLevel): string => {
    switch (level) {
      case "off":
        return tr("settings.bot.proactive.level.off");
      case "briefings_only":
        return tr("settings.bot.proactive.level.briefingsOnly");
      case "balanced":
        return tr("settings.bot.proactive.level.balanced");
      case "proactive":
        return tr("settings.bot.proactive.level.proactive");
    }
  };

  const weekdayLabel = (day: number): string => {
    switch (day) {
      case 0:
        return tr("settings.bot.proactive.weekday.sun");
      case 1:
        return tr("settings.bot.proactive.weekday.mon");
      case 2:
        return tr("settings.bot.proactive.weekday.tue");
      case 3:
        return tr("settings.bot.proactive.weekday.wed");
      case 4:
        return tr("settings.bot.proactive.weekday.thu");
      case 5:
        return tr("settings.bot.proactive.weekday.fri");
      default:
        return tr("settings.bot.proactive.weekday.sat");
    }
  };

  const toggleWeekday = (day: number) => {
    const add = !settings.morningBriefingWeekdays.includes(day);
    void commitSettings((latest) => ({
      ...latest,
      morningBriefingWeekdays: add
        ? [...new Set([...latest.morningBriefingWeekdays, day])].sort((a, b) => a - b)
        : latest.morningBriefingWeekdays.filter((d) => d !== day),
    }));
  };

  const handleSaveTimezone = () => {
    const trimmed = timezoneDraft.trim();
    if (trimmed === (settings.timezone ?? "")) return;
    void commitSettings(({ timezone: _old, ...rest }) => (trimmed.length > 0 ? { ...rest, timezone: trimmed } : rest));
  };

  const handleSaveCooldown = () => {
    const parsed = Number.parseInt(cooldownDraft, 10);
    const clamped = Number.isFinite(parsed) ? Math.min(1440, Math.max(5, parsed)) : 30;
    setCooldownDraft(String(clamped));
    void commitSettings((latest) => ({ ...latest, nudgeCooldownMinutes: clamped }));
  };

  const handlePauseFor = (preset: "1h" | "4h") => {
    const until = computeProactiveSnoozeUntilMs(now().getTime(), preset);
    void commitSettings((latest) => ({ ...latest, paused: false, pausedUntilMs: until }));
  };

  const handlePauseIndefinitely = () => {
    void commitSettings(({ pausedUntilMs: _old, ...rest }) => ({ ...rest, paused: true }));
  };

  const handleResume = () => {
    void commitSettings(({ pausedUntilMs: _old, ...rest }) => ({ ...rest, paused: false }));
  };

  const handleSaveSlackChannels = () => {
    const idsList = parseCsvTokens(slackChannelsDraft);
    void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, slackChannelIds: idsList } }));
  };

  const handleSaveDiscordChannels = () => {
    const idsList = parseCsvTokens(discordChannelsDraft);
    void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, discordChannelIds: idsList } }));
  };

  const handleDiscordTokenAction = async (token: string | undefined) => {
    if (!editable || tokenBusy) return;
    setTokenBusy(true);
    setError(null);
    setTokenMessage(null);
    try {
      const res = await runProactiveAction(
        client,
        token !== undefined
          ? { action: "update_discord_token", token }
          : { action: "update_discord_token" },
      );
      setTokenBusy(false);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("settings.bot.commandFailed"));
        return;
      }
      if (res.result?.status) setStatus(res.result.status);
      setDiscordTokenDraft("");
      setTokenMessage(
        token !== undefined
          ? tr("settings.bot.proactive.discordTokenSaved")
          : tr("settings.bot.proactive.discordTokenCleared"),
      );
    } catch (err: unknown) {
      setTokenBusy(false);
      setError(err instanceof Error ? err.message : tr("settings.bot.commandFailed"));
    }
  };

  const handleUnmute = async (kind: ProactiveSourceKind, sourceId: string) => {
    if (!editable || saving) return;
    setSaving(true);
    setError(null);
    try {
      const res = await runProactiveAction(client, {
        action: "mute_source",
        kind,
        sourceId,
        muted: false,
      });
      setSaving(false);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("settings.bot.commandFailed"));
        return;
      }
      if (res.result?.status) setStatus(res.result.status);
    } catch (err: unknown) {
      setSaving(false);
      setError(err instanceof Error ? err.message : tr("settings.bot.commandFailed"));
    }
  };

  const loadAudit = async () => {
    if (connection !== "open") return;
    setAuditLoading(true);
    setAuditError(null);
    try {
      const res = await runProactiveAction(client, { action: "list_audit", limit: 30 });
      setAuditLoading(false);
      if (res.ok && res.result?.audit) {
        setAuditEntries(res.result.audit);
      } else {
        setAuditError(res.errorMessage ?? tr("settings.bot.proactive.auditError"));
      }
    } catch (err: unknown) {
      setAuditLoading(false);
      setAuditError(err instanceof Error ? err.message : tr("settings.bot.proactive.auditError"));
    }
  };

  const handleToggleAudit = () => {
    const nextOpen = !auditOpen;
    setAuditOpen(nextOpen);
    if (nextOpen) {
      void loadAudit();
    }
  };

  const handleRunNow = async () => {
    if (!editable || runBusy) return;
    setRunBusy(true);
    setRunMessage(null);
    setError(null);
    try {
      const res = await runProactiveAction(client, { action: "run_now", forceIncludeRecent: true });
      setRunBusy(false);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("settings.bot.commandFailed"));
        return;
      }
      if (res.result?.status) setStatus(res.result.status);
      if (res.result?.runOutcome === "surfaced") {
        const count = res.result.briefings?.[0]?.items.length ?? 0;
        setRunMessage(tr("botHome.proactive.runSurfaced", { count }));
      } else if (res.result?.runOutcome === "nothing_to_do") {
        setRunMessage(tr("botHome.proactive.runNothingNew"));
      } else if (res.result?.runOutcome === "paused") {
        setRunMessage(tr("botHome.proactive.inspectorPaused"));
      } else if (res.result?.message) {
        setRunMessage(res.result.message);
      }
      if (auditOpen) {
        void loadAudit();
      }
    } catch (err: unknown) {
      setRunBusy(false);
      setError(err instanceof Error ? err.message : tr("settings.bot.commandFailed"));
    }
  };

  const mutedEntries: Array<{ readonly kind: ProactiveSourceKind; readonly id: string }> = [
    ...settings.mutedRepos.map((id) => ({ kind: "github" as const, id })),
    ...settings.mutedChannels.map((id) => ({
      kind: (id.startsWith("discord:") ? "discord" : "slack") as ProactiveSourceKind,
      id,
    })),
    ...settings.mutedProjects.map((id) => ({ kind: "threads" as const, id })),
  ];

  const discordConfigured = effectiveStatus?.discordTokenConfigured === true;

  return (
    <BotCard
      title={tr("settings.bot.proactive.title")}
      description={tr("settings.bot.proactive.description")}
      data="proactive"
      id={PROACTIVE_SETTINGS_ANCHOR}
      busy={saving || runBusy || tokenBusy}
    >
      {/* The chat is the main way to control this. The card below is the secondary place. */}
      <span data-proactive-talk-note="" style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
        {tr("settings.bot.proactive.talkNote")}
      </span>

      <ProactiveStatusHeader settings={settings} status={effectiveStatus} quietHours={quietHours} nowMs={nowMs} />

      {/* Master switch */}
      <div
        style={{
          alignItems: "center",
          display: "flex",
          gap: 16,
          justifyContent: "space-between",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={{ color: "var(--fg-primary)", fontSize: 13, fontWeight: 500, lineHeight: "18px" }}>
            {tr("settings.bot.proactive.enableTitle")}
          </span>
          <span style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
            {tr("settings.bot.proactive.enableDescription")}
          </span>
        </div>
        <Toggle
          on={settings.enabled}
          disabled={locked}
          label={tr("settings.bot.proactive.enableTitle")}
          onChange={(next) => {
            void commitSettings((latest) => ({ ...latest, enabled: next }));
          }}
        />
      </div>

      {/* Proactivity Level */}
      <div style={rowDividerStyle}>
        <div style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500, lineHeight: "16px" }}>
          {tr("settings.bot.proactive.levelTitle")}
        </div>
        <div
          role="radiogroup"
          aria-label={tr("settings.bot.proactive.levelTitle")}
          data-proactive-level-group=""
          style={{ display: "flex", flexWrap: "wrap", gap: 6 }}
        >
          {LEVELS.map((level) => {
            const active = settings.proactivityLevel === level;
            return (
              <button
                key={level}
                type="button"
                role="radio"
                aria-checked={active}
                data-proactive-level={level}
                disabled={disabled}
                onClick={() => void commitSettings((latest) => ({ ...latest, proactivityLevel: level }))}
                style={{
                  appearance: "none",
                  backgroundColor: active ? "var(--fg-primary)" : "var(--surface-well)",
                  border: active
                    ? "1px solid var(--fg-primary)"
                    : "1px solid var(--border-bevel-inner)",
                  borderRadius: 8,
                  color: active ? "var(--fg-on-primary)" : "var(--fg-primary)",
                  cursor: disabled ? "default" : "pointer",
                  fontFamily: "var(--font-sans)",
                  fontSize: 12,
                  fontWeight: 500,
                  lineHeight: "16px",
                  minHeight: 28,
                  opacity: disabled ? 0.5 : 1,
                  padding: "4px 10px",
                }}
              >
                {levelLabel(level)}
              </button>
            );
          })}
        </div>
      </div>

      {/* Morning Briefing Schedule */}
      <div style={rowDividerStyle}>
        <div style={{ alignItems: "center", display: "flex", gap: 16, justifyContent: "space-between" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={{ color: "var(--fg-primary)", fontSize: 13, fontWeight: 500, lineHeight: "18px" }}>
              {tr("settings.bot.proactive.morningTitle")}
            </span>
            <span style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
              {tr("settings.bot.proactive.morningDescription")}
            </span>
          </div>
          <Toggle
            on={settings.morningBriefingEnabled}
            disabled={disabled}
            label={tr("settings.bot.proactive.morningTitle")}
            onChange={(next) => void commitSettings((latest) => ({ ...latest, morningBriefingEnabled: next }))}
          />
        </div>

        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 10 }}>
          <label
            htmlFor={ids + "-time"}
            style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 }}
          >
            {tr("settings.bot.proactive.timeLabel")}
          </label>
          <input
            id={ids + "-time"}
            type="time"
            data-proactive-time-input=""
            aria-describedby={settings.morningBriefingTime === DEFAULT_PROACTIVE_BOT_SETTINGS.morningBriefingTime ? ids + "-time-note" : undefined}
            value={settings.morningBriefingTime}
            disabled={disabled}
            onChange={(e) => {
              const value = e.currentTarget.value;
              void commitSettings((latest) => ({ ...latest, morningBriefingTime: value }));
            }}
            style={{ ...inputStyle, fontVariantNumeric: "tabular-nums", width: 112 }}
          />

          <label
            htmlFor={ids + "-tz"}
            style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 }}
          >
            {tr("settings.bot.proactive.timezoneLabel")}
          </label>
          <input
            id={ids + "-tz"}
            type="text"
            data-proactive-timezone-input=""
            value={timezoneDraft}
            placeholder={tr("settings.bot.proactive.timezonePlaceholder")}
            disabled={disabled}
            onChange={(e) => setTimezoneDraft(e.currentTarget.value)}
            onBlur={handleSaveTimezone}
            style={{ ...inputStyle, width: 168 }}
          />
        </div>

        {/* The host spreads the untouched default over 15 minutes; a time the person picked is kept. */}
        {settings.morningBriefingTime === DEFAULT_PROACTIVE_BOT_SETTINGS.morningBriefingTime ? (
          <span id={ids + "-time-note"} data-proactive-time-note="" style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
            {tr("settings.bot.proactive.timeDefaultNote")}
          </span>
        ) : null}

        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
          {WEEKDAYS.map((day) => {
            const active = settings.morningBriefingWeekdays.includes(day);
            return (
              <button
                key={day}
                type="button"
                aria-pressed={active}
                data-proactive-weekday={day}
                disabled={disabled}
                onClick={() => toggleWeekday(day)}
                style={{
                  appearance: "none",
                  backgroundColor: active ? "var(--fg-primary)" : "var(--surface-well)",
                  border: active
                    ? "1px solid var(--fg-primary)"
                    : "1px solid var(--border-bevel-inner)",
                  borderRadius: 999,
                  color: active ? "var(--fg-on-primary)" : "var(--fg-muted)",
                  cursor: disabled ? "default" : "pointer",
                  fontFamily: "var(--font-sans)",
                  fontSize: 12,
                  fontWeight: 500,
                  lineHeight: "16px",
                  minHeight: 26,
                  minWidth: 38,
                  opacity: disabled ? 0.5 : 1,
                  padding: "3px 8px",
                }}
              >
                {weekdayLabel(day)}
              </button>
            );
          })}
        </div>
      </div>

      {/* Contextual Nudges */}
      <div style={rowDividerStyle}>
        <div style={{ alignItems: "center", display: "flex", gap: 16, justifyContent: "space-between" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={{ color: "var(--fg-primary)", fontSize: 13, fontWeight: 500, lineHeight: "18px" }}>
              {tr("settings.bot.proactive.nudgesTitle")}
            </span>
            <span style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
              {tr("settings.bot.proactive.nudgesDescription")}
            </span>
          </div>
          <Toggle
            on={settings.contextualNudgesEnabled}
            disabled={disabled}
            label={tr("settings.bot.proactive.nudgesTitle")}
            onChange={(next) =>
              void commitSettings((latest) => ({ ...latest, contextualNudgesEnabled: next }))
            }
          />
        </div>
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
          <label
            htmlFor={ids + "-cooldown"}
            style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 }}
          >
            {tr("settings.bot.proactive.cooldownLabel")}
          </label>
          <input
            id={ids + "-cooldown"}
            type="number"
            min={5}
            max={1440}
            data-proactive-cooldown-input=""
            value={cooldownDraft}
            disabled={disabled}
            onChange={(e) => setCooldownDraft(e.currentTarget.value)}
            onBlur={handleSaveCooldown}
            style={{ ...inputStyle, fontVariantNumeric: "tabular-nums", width: 88 }}
          />
        </div>
      </div>

      {/* Pause / Snooze */}
      <div style={rowDividerStyle}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ color: "var(--fg-primary)", fontSize: 13, fontWeight: 500, lineHeight: "18px" }}>
            {tr("settings.bot.proactive.pauseTitle")}
          </span>
          <span
            data-proactive-pause-status=""
            style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}
          >
            {settings.paused
              ? tr("settings.bot.proactive.pausedIndefinitelyStatus")
              : isPausedUntil && settings.pausedUntilMs !== undefined
                ? tr("settings.bot.proactive.pausedUntilStatus", {
                    time: formatProactiveDateTime(settings.pausedUntilMs),
                  })
                : tr("settings.bot.proactive.pauseActiveStatus")}
          </span>
        </div>
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
          <Button disabled={disabled} onClick={() => handlePauseFor("1h")}>
            {tr("settings.bot.proactive.pause1h")}
          </Button>
          <Button disabled={disabled} onClick={() => handlePauseFor("4h")}>
            {tr("settings.bot.proactive.pause4h")}
          </Button>
          <Button disabled={disabled} onClick={handlePauseIndefinitely}>
            {tr("settings.bot.proactive.pauseIndefinitely")}
          </Button>
          {isPaused ? (
            <Button primary disabled={disabled} onClick={handleResume}>
              {tr("settings.bot.proactive.resume")}
            </Button>
          ) : null}
        </div>
      </div>

      {/* Per-source controls */}
      <div style={rowDividerStyle}>
        <div style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500, lineHeight: "16px" }}>
          {tr("settings.bot.proactive.sourcesTitle")}
        </div>

        <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
          <span style={{ color: "var(--fg-primary)", fontSize: 13 }}>
            {tr("settings.bot.proactive.sourceThreads")}
          </span>
          <Toggle
            on={settings.sources.threadsEnabled}
            disabled={disabled}
            label={tr("settings.bot.proactive.sourceThreads")}
            onChange={(next) =>
              void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, threadsEnabled: next } }))
            }
          />
        </div>

        <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
          <span style={{ color: "var(--fg-primary)", fontSize: 13 }}>
            {tr("settings.bot.proactive.sourceGithub")}
          </span>
          <Toggle
            on={settings.sources.githubEnabled}
            disabled={disabled}
            label={tr("settings.bot.proactive.sourceGithub")}
            onChange={(next) =>
              void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, githubEnabled: next } }))
            }
          />
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span style={{ color: "var(--fg-primary)", fontSize: 13 }}>
              {tr("settings.bot.proactive.sourceSlack")}
            </span>
            <Toggle
              on={settings.sources.slackEnabled}
              disabled={disabled}
              label={tr("settings.bot.proactive.sourceSlack")}
              onChange={(next) =>
                void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, slackEnabled: next } }))
              }
            />
          </div>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
            <input
              type="text"
              aria-label={tr("settings.bot.proactive.slackChannelsLabel")}
              data-proactive-slack-channels=""
              value={slackChannelsDraft}
              placeholder={tr("settings.bot.proactive.slackChannelsPlaceholder")}
              disabled={disabled}
              onChange={(e) => setSlackChannelsDraft(e.currentTarget.value)}
              style={{ ...inputStyle, flex: "1 1 220px", minWidth: 0 }}
            />
            <Button disabled={disabled} onClick={handleSaveSlackChannels}>
              {tr("settings.bot.save")}
            </Button>
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span style={{ color: "var(--fg-primary)", fontSize: 13 }}>
              {tr("settings.bot.proactive.sourceDiscord")}
            </span>
            <Toggle
              on={settings.sources.discordEnabled}
              disabled={disabled}
              label={tr("settings.bot.proactive.sourceDiscord")}
              onChange={(next) =>
                void commitSettings((latest) => ({ ...latest, sources: { ...latest.sources, discordEnabled: next } }))
              }
            />
          </div>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
            <input
              type="text"
              aria-label={tr("settings.bot.proactive.discordChannelsLabel")}
              data-proactive-discord-channels=""
              value={discordChannelsDraft}
              placeholder={tr("settings.bot.proactive.discordChannelsPlaceholder")}
              disabled={disabled}
              onChange={(e) => setDiscordChannelsDraft(e.currentTarget.value)}
              style={{ ...inputStyle, flex: "1 1 220px", minWidth: 0 }}
            />
            <Button disabled={disabled} onClick={handleSaveDiscordChannels}>
              {tr("settings.bot.save")}
            </Button>
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 6, paddingTop: 4 }}>
            <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
              <label
                htmlFor={ids + "-discord-token"}
                style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 }}
              >
                {tr("settings.bot.proactive.discordTokenLabel")}
              </label>
              <span
                data-proactive-discord-token-status=""
                style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 }}
              >
                {discordConfigured
                  ? tr("settings.bot.proactive.tokenConfigured")
                  : tr("settings.bot.proactive.tokenNotConfigured")}
              </span>
            </div>
            <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
              <input
                id={ids + "-discord-token"}
                type="password"
                autoComplete="off"
                data-proactive-discord-token-input=""
                value={discordTokenDraft}
                placeholder={tr("settings.bot.proactive.discordTokenPlaceholder")}
                disabled={!editable || !settings.enabled || tokenBusy}
                onChange={(e) => setDiscordTokenDraft(e.currentTarget.value)}
                style={{ ...inputStyle, flex: "1 1 200px", minWidth: 0 }}
              />
              <Button
                disabled={!editable || !settings.enabled || tokenBusy || discordTokenDraft.trim().length === 0}
                onClick={() => void handleDiscordTokenAction(discordTokenDraft.trim())}
              >
                {tr("settings.bot.proactive.saveToken")}
              </Button>
              {discordConfigured ? (
                <Button
                  disabled={!editable || !settings.enabled || tokenBusy}
                  onClick={() => void handleDiscordTokenAction(undefined)}
                >
                  {tr("settings.bot.proactive.clearToken")}
                </Button>
              ) : null}
            </div>
            {tokenMessage ? (
              <div role="status" style={{ color: "var(--fg-muted)", fontSize: 12 }}>
                {tokenMessage}
              </div>
            ) : null}
          </div>
        </div>
      </div>

      {/* Muted Sources */}
      <div style={rowDividerStyle}>
        <div style={{ color: "var(--fg-muted)", fontSize: 12, fontWeight: 500, lineHeight: "16px" }}>
          {tr("settings.bot.proactive.mutedTitle")}
        </div>
        {mutedEntries.length === 0 ? (
          <div style={{ color: "var(--fg-faint)", fontSize: 12 }}>
            {tr("settings.bot.proactive.mutedEmpty")}
          </div>
        ) : (
          <div data-proactive-muted-list="" style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            {mutedEntries.map((entry) => (
              <span
                key={`${entry.kind}:${entry.id}`}
                data-proactive-muted-chip={entry.id}
                style={{
                  alignItems: "center",
                  backgroundColor: "var(--surface-code-well)",
                  border: "1px solid var(--border-subtle)",
                  borderRadius: 999,
                  color: "var(--fg-primary)",
                  display: "inline-flex",
                  fontSize: 12,
                  gap: 6,
                  lineHeight: "16px",
                  padding: "3px 8px 3px 10px",
                }}
              >
                <span>{entry.id}</span>
                <button
                  type="button"
                  data-proactive-unmute={entry.id}
                  disabled={disabled}
                  onClick={() => void handleUnmute(entry.kind, entry.id)}
                  style={{
                    appearance: "none",
                    background: "transparent",
                    border: "none",
                    color: "var(--fg-muted)",
                    cursor: disabled ? "default" : "pointer",
                    fontFamily: "var(--font-sans)",
                    fontSize: 12,
                    fontWeight: 500,
                    padding: 0,
                  }}
                >
                  {tr("settings.bot.proactive.unmute")}
                </button>
              </span>
            ))}
          </div>
        )}
      </div>

      {/* Manual Run & Recent Activity Log */}
      <div style={rowDividerStyle}>
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
          <Button primary disabled={disabled || runBusy} onClick={() => void handleRunNow()}>
            {runBusy ? tr("botHome.proactive.running") : tr("botHome.proactive.runNow")}
          </Button>
          <Button disabled={connection !== "open"} onClick={handleToggleAudit}>
            {tr("settings.bot.proactive.auditToggle")}
          </Button>
          {runMessage ? (
            <span
              role="status"
              data-proactive-run-result=""
              style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "16px" }}
            >
              {runMessage}
            </span>
          ) : null}
        </div>

        {auditOpen ? (
          <div
            data-proactive-audit-log=""
            style={{
              backgroundColor: "var(--surface-code-well)",
              border: "1px solid var(--border-subtle)",
              borderRadius: 10,
              display: "flex",
              flexDirection: "column",
              overflow: "hidden",
            }}
          >
            {auditLoading ? (
              <div style={{ color: "var(--fg-muted)", fontSize: 12, padding: "10px 12px" }}>
                {tr("settings.bot.proactive.auditLoading")}
              </div>
            ) : auditError ? (
              <div
                style={{
                  alignItems: "center",
                  display: "flex",
                  gap: 10,
                  justifyContent: "space-between",
                  padding: "10px 12px",
                }}
              >
                <InlineError>{auditError}</InlineError>
                <Button onClick={() => void loadAudit()}>{tr("settings.memory.retry")}</Button>
              </div>
            ) : auditEntries.length === 0 ? (
              <div style={{ color: "var(--fg-muted)", fontSize: 12, padding: "10px 12px" }}>
                {tr("settings.bot.proactive.auditEmpty")}
              </div>
            ) : (
              auditEntries.map((entry, idx) => (
                <div
                  key={entry.id}
                  data-proactive-audit-row={entry.outcome}
                  style={{
                    borderTop: idx > 0 ? "1px solid var(--border-subtle)" : "none",
                    display: "flex",
                    flexDirection: "column",
                    fontVariantNumeric: "tabular-nums",
                    gap: 2,
                    padding: "8px 12px",
                  }}
                >
                  <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
                    <span style={{ color: "var(--fg-primary)", fontSize: 12, fontWeight: 500 }}>
                      {tr("settings.bot.proactive.auditHeadline", {
                        outcome: tr(proactiveOutcomeLabelKey(entry.outcome)),
                        tokens: entry.tokenCostEst,
                      })}
                    </span>
                    <span style={{ color: "var(--fg-faint)", fontSize: 12 }}>
                      {formatProactiveDateTime(entry.createdAtMs)}
                    </span>
                  </div>
                  {entry.detail ? (
                    <div style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "16px" }}>
                      {entry.detail}
                    </div>
                  ) : null}
                </div>
              ))
            )}
          </div>
        ) : null}
      </div>

      {error ? <InlineError>{error}</InlineError> : null}
    </BotCard>
  );
}
