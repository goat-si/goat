import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import {
  hasActiveProactiveSocket,
  muteProactiveSource,
  refreshProactiveAudit,
  refreshProactiveBriefings,
  runProactiveNow,
  updateDiscordPassiveToken,
  updateProactiveBotSettings,
  useMobileProactiveState,
  type ProactiveAuditOutcome,
  type ProactiveBotSettings,
  type ProactiveLevel,
  type ProactiveSourceKind,
} from "../goat-bot/proactiveClient";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

const TIME_PATTERN = /^([01]\d|2[0-3]):[0-5]\d$/;

// Shown until the computer's settings arrive: every switch off, and nothing can be saved from it.
const UNLOADED_SETTINGS: ProactiveBotSettings = {
  ...DEFAULT_PROACTIVE_BOT_SETTINGS,
  enabled: false,
  morningBriefingEnabled: false,
  contextualNudgesEnabled: false,
  sources: {
    ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources,
    threadsEnabled: false,
    githubEnabled: false,
  },
};

function parseChannelIdList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,]+/)) {
    const trimmed = part.trim();
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

function outcomeLabel(outcome: ProactiveAuditOutcome, gt: SafeGTFn): string {
  switch (outcome) {
    case "surfaced":
      return gt("Briefing delivered");
    case "nothing_to_do":
      return gt("No new activity");
    case "deferred_quiet_hours":
      return gt("Deferred for quiet hours");
    case "paused":
      return gt("Paused");
    case "budget_paused":
      return gt("Daily budget reached");
    case "missed_beyond_grace":
      return gt("Missed schedule window");
    case "pool_not_primary":
      return gt("Standby host skipped");
    case "conflict_skipped":
      return gt("Skipped on conflict");
    case "error":
      return gt("Run failed");
  }
}

export function MobileProactiveBotSection({
  environmentId,
  computer,
  connected,
  canWrite,
}: {
  readonly environmentId: EnvironmentId;
  readonly computer: string;
  readonly connected: boolean;
  readonly canWrite: boolean;
}) {
  const gt = useSafeGT();
  const proactive = useMobileProactiveState(environmentId);
  const settings: ProactiveBotSettings = proactive.settings ?? UNLOADED_SETTINGS;
  const [saving, setSaving] = useState(false);
  const [runningNow, setRunningNow] = useState(false);
  const [loadingAudit, setLoadingAudit] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const [timeDraft, setTimeDraft] = useState(settings.morningBriefingTime);
  const [slackIdsDraft, setSlackIdsDraft] = useState(settings.sources.slackChannelIds.join(", "));
  const [discordIdsDraft, setDiscordIdsDraft] = useState(
    settings.sources.discordChannelIds.join(", "),
  );
  const [discordTokenDraft, setDiscordTokenDraft] = useState("");
  const [hydratedEnvId, setHydratedEnvId] = useState<EnvironmentId | null>(null);

  // Sync draft inputs when host settings update cleanly from server.
  // oxlint-disable-next-line goat/react-effect-budget -- keeps local text drafts in sync with incoming host settings.
  useEffect(() => {
    if (proactive.settings) {
      setTimeDraft(proactive.settings.morningBriefingTime);
      setSlackIdsDraft(proactive.settings.sources.slackChannelIds.join(", "));
      setDiscordIdsDraft(proactive.settings.sources.discordChannelIds.join(", "));
    }
  }, [proactive.settings]);

  // oxlint-disable-next-line goat/react-effect-budget -- fetches proactive status and recent audit rows when connected.
  useEffect(() => {
    if (!connected || !hasActiveProactiveSocket(environmentId)) return;
    if (hydratedEnvId === environmentId) return;
    setHydratedEnvId(environmentId);
    void refreshProactiveBriefings(environmentId, 5);
    void refreshProactiveAudit(environmentId, 5);
  }, [connected, environmentId, hydratedEnvId]);

  const effectiveCanWrite =
    proactive.settings !== null &&
    connected &&
    canWrite &&
    (proactive.connected ? proactive.canWriteSettings : true);
  const effectiveCanOperate =
    connected && (proactive.connected ? proactive.canOperate : canWrite);
  const controlsDisabled = !effectiveCanWrite || saving;

  const saveSettings = async (next: ProactiveBotSettings) => {
    if (controlsDisabled) return;
    setSaving(true);
    setError(null);
    setFeedback(null);
    const res = await updateProactiveBotSettings(environmentId, next);
    setSaving(false);
    if (!res.ok) {
      setError(res.message);
    }
  };

  const handleSaveTime = () => {
    const trimmed = timeDraft.trim();
    if (!TIME_PATTERN.test(trimmed)) {
      setError(gt("Enter time as HH:MM in 24-hour format (for example 08:30)."));
      return;
    }
    void saveSettings({ ...settings, morningBriefingTime: trimmed });
  };

  const handleSaveSlackChannels = () => {
    const nextIds = parseChannelIdList(slackIdsDraft);
    void saveSettings({
      ...settings,
      sources: { ...settings.sources, slackChannelIds: nextIds },
    });
  };

  const handleSaveDiscordChannels = () => {
    const nextIds = parseChannelIdList(discordIdsDraft);
    void saveSettings({
      ...settings,
      sources: { ...settings.sources, discordChannelIds: nextIds },
    });
  };

  const handleSaveDiscordToken = async () => {
    const trimmed = discordTokenDraft.trim();
    if (!effectiveCanWrite || saving || trimmed.length === 0) return;
    setSaving(true);
    setError(null);
    setFeedback(null);
    const res = await updateDiscordPassiveToken(environmentId, trimmed);
    setSaving(false);
    if (!res.ok) {
      setError(res.message);
      return;
    }
    setDiscordTokenDraft("");
    setFeedback(res.data.message ?? gt("Discord passive bot token saved."));
  };

  const handleClearDiscordToken = async () => {
    if (!effectiveCanWrite || saving) return;
    setSaving(true);
    setError(null);
    setFeedback(null);
    const res = await updateDiscordPassiveToken(environmentId);
    setSaving(false);
    if (!res.ok) {
      setError(res.message);
      return;
    }
    setDiscordTokenDraft("");
    setFeedback(res.data.message ?? gt("Discord passive bot token cleared."));
  };

  const handleRunNow = async () => {
    if (!effectiveCanOperate || runningNow) return;
    setRunningNow(true);
    setError(null);
    setFeedback(null);
    const res = await runProactiveNow(environmentId, true);
    setRunningNow(false);
    if (!res.ok) {
      setError(res.message);
      return;
    }
    setFeedback(
      res.data.message ??
        (res.data.runOutcome ? outcomeLabel(res.data.runOutcome, gt) : gt("Briefing check finished.")),
    );
    void refreshProactiveAudit(environmentId, 5);
  };

  const handleRefreshAudit = async () => {
    if (!connected || loadingAudit) return;
    setLoadingAudit(true);
    setError(null);
    const res = await refreshProactiveAudit(environmentId, 5);
    setLoadingAudit(false);
    if (!res.ok) {
      setError(res.message);
    }
  };

  const handleUnmute = async (kind: ProactiveSourceKind, sourceId: string) => {
    if (!effectiveCanOperate || saving) return;
    setSaving(true);
    setError(null);
    const res = await muteProactiveSource(environmentId, kind, sourceId, false);
    setSaving(false);
    if (!res.ok) {
      setError(res.message);
    }
  };

  const levelChoices: ReadonlyArray<{
    readonly value: ProactiveLevel;
    readonly label: string;
    readonly description: string;
  }> = [
    {
      value: "off",
      label: gt("Off"),
      description: gt("Pause all briefings and nudges."),
    },
    {
      value: "briefings_only",
      label: gt("Briefings only"),
      description: gt("Scheduled morning briefings without interrupting nudges."),
    },
    {
      value: "balanced",
      label: gt("Balanced"),
      description: gt("Morning briefings plus high-signal contextual nudges."),
    },
    {
      value: "proactive",
      label: gt("Proactive"),
      description: gt("More frequent nudges across opted-in sources."),
    },
  ];

  const isTemporarilyPaused =
    !settings.paused &&
    typeof settings.pausedUntilMs === "number" &&
    settings.pausedUntilMs > Date.now();
  const isPaused = settings.paused || isTemporarilyPaused;

  const mutedEntries: Array<{ readonly kind: ProactiveSourceKind; readonly sourceId: string }> = [
    ...settings.mutedProjects.map((sourceId) => ({ kind: "threads" as const, sourceId })),
    ...settings.mutedRepos.map((sourceId) => ({ kind: "github" as const, sourceId })),
    ...settings.mutedChannels.map((sourceId) => ({
      kind: sourceId.startsWith("discord:") ? ("discord" as const) : ("slack" as const),
      sourceId,
    })),
  ];

  const weekdaysLabel =
    settings.morningBriefingWeekdays.length === 7 ? gt("Every day") : gt("Weekdays (Mon to Fri)");

  return (
    <>
      <SettingsSection title={gt("Proactive Bot")}>
        <SettingsSwitchRow
          label={gt("Enable Proactive Bot")}
          subtitle={gt(
            "Build incremental project memory and deliver private morning briefings or high-signal nudges.",
          )}
          value={settings.enabled}
          disabled={controlsDisabled}
          onValueChange={(value) => void saveSettings({ ...settings, enabled: value })}
        />
        <SettingsSwitchRow
          label={gt("Morning briefing")}
          subtitle={gt("Deliver one daily summary on your schedule.")}
          value={settings.morningBriefingEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({ ...settings, morningBriefingEnabled: value })
          }
        />
        <SettingsSwitchRow
          label={gt("Contextual nudges")}
          subtitle={gt("Surface urgent failures or channel mentions outside quiet hours.")}
          value={settings.contextualNudgesEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({ ...settings, contextualNudgesEnabled: value })
          }
        />
        <SettingsRow
          icon="bolt"
          label={gt("Run briefing now")}
          value={runningNow ? gt("Running...") : feedback ?? undefined}
          disabled={!effectiveCanOperate || runningNow || !settings.enabled}
          onPress={() => void handleRunNow()}
        />
        {isPaused ? (
          <SettingsRow
            icon="play"
            label={gt("Resume Proactive Bot")}
            value={
              settings.paused
                ? gt("Paused indefinitely")
                : gt("Paused temporarily")
            }
            disabled={controlsDisabled}
            onPress={() => {
              const { pausedUntilMs: _cleared, ...rest } = settings;
              void saveSettings({ ...rest, paused: false });
            }}
          />
        ) : (
          <>
            <SettingsRow
              icon="pause"
              label={gt("Pause for 4 hours")}
              disabled={controlsDisabled || !settings.enabled}
              onPress={() =>
                void saveSettings({
                  ...settings,
                  paused: false,
                  pausedUntilMs: Date.now() + 4 * 60 * 60 * 1000,
                })
              }
            />
            <SettingsRow
              icon="pause"
              label={gt("Pause until resumed")}
              disabled={controlsDisabled || !settings.enabled}
              onPress={() => {
                const { pausedUntilMs: _cleared, ...rest } = settings;
                void saveSettings({ ...rest, paused: true });
              }}
            />
          </>
        )}
      </SettingsSection>

      <SettingsSection title={gt("Proactivity level")}>
        {levelChoices.map((choice, index) => (
          <SettingsChoiceRow
            key={choice.value}
            label={choice.label}
            description={choice.description}
            selected={settings.proactivityLevel === choice.value}
            separated={index > 0}
            disabled={controlsDisabled || !settings.enabled}
            onPress={() =>
              void saveSettings({ ...settings, proactivityLevel: choice.value })
            }
          />
        ))}
      </SettingsSection>

      <SettingsSection title={gt("Morning schedule")}>
        <View className="gap-2 bg-grouped-card px-4 py-3">
          <Text className="text-xs font-goat-medium text-foreground-muted">
            {gt("Briefing time (24-hour HH:MM)")}
          </Text>
          <View className="flex-row items-center gap-2">
            <TextInput
              accessibilityLabel={gt("Morning briefing time")}
              value={timeDraft}
              editable={!controlsDisabled && settings.enabled}
              onChangeText={setTimeDraft}
              placeholder="08:30"
              className="min-h-[44px] flex-1 rounded-lg border border-input-border bg-input px-3 text-sm text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Save briefing time")}
              disabled={controlsDisabled || !settings.enabled}
              onPress={handleSaveTime}
              className="min-h-[44px] justify-center rounded-lg bg-primary px-4 active:opacity-80"
            >
              <Text className="text-xs font-goat-semibold text-primary-foreground">
                {gt("Save")}
              </Text>
            </Pressable>
          </View>
        </View>
        <SettingsRow
          icon="clock"
          label={gt("Briefing days")}
          value={weekdaysLabel}
          disabled={controlsDisabled || !settings.enabled}
          onPress={() =>
            void saveSettings({
              ...settings,
              morningBriefingWeekdays:
                settings.morningBriefingWeekdays.length === 7
                  ? [1, 2, 3, 4, 5]
                  : [0, 1, 2, 3, 4, 5, 6],
            })
          }
        />
      </SettingsSection>

      <SettingsSection title={gt("Proactive sources")}>
        <SettingsSwitchRow
          label={gt("Threads")}
          subtitle={gt("Include thread completions, blockers, and pending requests.")}
          value={settings.sources.threadsEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({
              ...settings,
              sources: { ...settings.sources, threadsEnabled: value },
            })
          }
        />
        <SettingsSwitchRow
          label={gt("GitHub")}
          subtitle={gt("Include pull requests, CI checks, and reviews.")}
          value={settings.sources.githubEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({
              ...settings,
              sources: { ...settings.sources, githubEnabled: value },
            })
          }
        />
        <SettingsSwitchRow
          label={gt("Slack passive sweep")}
          subtitle={gt("Read opted-in Slack channels privately. Never auto-replies.")}
          value={settings.sources.slackEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({
              ...settings,
              sources: { ...settings.sources, slackEnabled: value },
            })
          }
        />
        <View className="gap-2 border-t border-border-subtle bg-grouped-card px-4 py-3">
          <Text className="text-xs font-goat-medium text-foreground-muted">
            {gt("Opted-in Slack channel IDs")}
          </Text>
          <View className="flex-row items-center gap-2">
            <TextInput
              accessibilityLabel={gt("Slack channel IDs")}
              value={slackIdsDraft}
              editable={!controlsDisabled && settings.enabled}
              onChangeText={setSlackIdsDraft}
              placeholder="C01234567, C09876543"
              className="min-h-[44px] flex-1 rounded-lg border border-input-border bg-input px-3 text-sm text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Save Slack channels")}
              disabled={controlsDisabled || !settings.enabled}
              onPress={handleSaveSlackChannels}
              className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3.5 active:opacity-70"
            >
              <Text className="text-xs font-goat-medium text-foreground">{gt("Save")}</Text>
            </Pressable>
          </View>
        </View>
        <SettingsSwitchRow
          label={gt("Discord passive sweep")}
          subtitle={gt("Read opted-in Discord channels privately. Never auto-replies.")}
          value={settings.sources.discordEnabled}
          disabled={controlsDisabled || !settings.enabled}
          onValueChange={(value) =>
            void saveSettings({
              ...settings,
              sources: { ...settings.sources, discordEnabled: value },
            })
          }
        />
        <View className="gap-2 border-t border-border-subtle bg-grouped-card px-4 py-3">
          <Text className="text-xs font-goat-medium text-foreground-muted">
            {gt("Opted-in Discord channel IDs")}
          </Text>
          <View className="flex-row items-center gap-2">
            <TextInput
              accessibilityLabel={gt("Discord channel IDs")}
              value={discordIdsDraft}
              editable={!controlsDisabled && settings.enabled}
              onChangeText={setDiscordIdsDraft}
              placeholder="123456789012345678"
              className="min-h-[44px] flex-1 rounded-lg border border-input-border bg-input px-3 text-sm text-foreground"
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Save Discord channels")}
              disabled={controlsDisabled || !settings.enabled}
              onPress={handleSaveDiscordChannels}
              className="min-h-[44px] justify-center rounded-lg border border-border bg-card px-3.5 active:opacity-70"
            >
              <Text className="text-xs font-goat-medium text-foreground">{gt("Save")}</Text>
            </Pressable>
          </View>
        </View>
        <View className="gap-2 border-t border-border-subtle bg-grouped-card px-4 py-3">
          <View className="flex-row items-center justify-between gap-2">
            <Text className="text-xs font-goat-medium text-foreground-muted">
              {gt("Discord passive bot token (write-only)")}
            </Text>
            <Text className="text-xs text-foreground-muted">
              {proactive.status?.discordTokenConfigured
                ? gt("Configured")
                : gt("Not configured")}
            </Text>
          </View>
          <TextInput
            accessibilityLabel={gt("Discord passive bot token")}
            value={discordTokenDraft}
            editable={!controlsDisabled}
            onChangeText={setDiscordTokenDraft}
            placeholder={gt("Paste Discord bot token")}
            secureTextEntry
            autoCorrect={false}
            autoCapitalize="none"
            autoComplete="off"
            textContentType="none"
            importantForAutofill="no"
            spellCheck={false}
            className="min-h-[44px] rounded-lg border border-input-border bg-input px-3 text-sm text-foreground"
          />
          <View className="flex-row gap-2">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Save Discord token")}
              disabled={controlsDisabled || discordTokenDraft.trim().length === 0}
              onPress={() => void handleSaveDiscordToken()}
              className="min-h-[44px] flex-1 items-center justify-center rounded-lg bg-primary px-4 active:opacity-80"
            >
              <Text className="text-xs font-goat-semibold text-primary-foreground">
                {gt("Save token")}
              </Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Clear Discord token")}
              disabled={controlsDisabled || !proactive.status?.discordTokenConfigured}
              onPress={() => void handleClearDiscordToken()}
              className="min-h-[44px] items-center justify-center rounded-lg border border-border bg-card px-4 active:opacity-70"
            >
              <Text className="text-xs font-goat-medium text-foreground">{gt("Clear")}</Text>
            </Pressable>
          </View>
        </View>
      </SettingsSection>

      {mutedEntries.length > 0 ? (
        <SettingsSection title={gt("Muted proactive sources")}>
          {mutedEntries.map((entry) => (
            <SettingsRow
              key={`${entry.kind}:${entry.sourceId}`}
              icon="slash.circle"
              label={entry.sourceId}
              value={gt("Unmute")}
              disabled={!effectiveCanOperate || saving}
              onPress={() => void handleUnmute(entry.kind, entry.sourceId)}
            />
          ))}
        </SettingsSection>
      ) : null}

      <SettingsSection title={gt("Proactive activity log")}>
        <SettingsRow
          icon="clock"
          label={gt("Refresh activity log")}
          value={loadingAudit ? gt("Loading...") : undefined}
          disabled={!connected || loadingAudit}
          onPress={() => void handleRefreshAudit()}
        />
        {proactive.audit.length === 0 ? (
          <View className="bg-grouped-card px-4 py-3">
            <Text className="text-xs text-foreground-muted">
              {gt("No recent proactive runs recorded yet.")}
            </Text>
          </View>
        ) : (
          proactive.audit.slice(0, 5).map((entry) => (
            <View
              key={entry.id}
              className="gap-1 border-t border-border-subtle bg-grouped-card px-4 py-3"
            >
              <View className="flex-row items-center justify-between gap-2">
                <Text className="text-xs font-goat-semibold text-foreground">
                  {outcomeLabel(entry.outcome, gt)}
                </Text>
                <Text className="text-xs text-foreground-muted">
                  {gt("{tokens} tok", { tokens: entry.tokenCostEst })}
                </Text>
              </View>
              {entry.detail.trim().length > 0 ? (
                <Text className="text-xs text-foreground-muted">{entry.detail}</Text>
              ) : null}
            </View>
          ))
        )}
      </SettingsSection>

      {!connected ? (
        <Text className="text-foreground-muted">
          {gt("Connect {computer} to change Proactive Bot settings.", { computer })}
        </Text>
      ) : !effectiveCanWrite ? (
        <Text className="text-foreground-muted">
          {gt("This device does not have permission to change Proactive Bot settings.")}
        </Text>
      ) : null}

      {error ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}
