import {
  GOAT2_NOTIFICATIONS_METHODS,
  type Goat2NotificationSettingsPatch,
  type Goat2NotificationSettingsReadResult,
  type Goat2NotificationSettingsUpdateResult,
  type HostNotificationSettings,
  type TurnCompleteNotificationMode,
} from "@goat2/client/notifications";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useState } from "react";
import { AppText as Text } from "../../components/ui/AppText";

import { useSafeGT } from "../../i18n/safeGT";
import { callGoat2NotificationsCommand } from "../agent-awareness/hostNotificationSettingsReader";
import { askForNotificationsIfNeverAsked } from "../agent-awareness/notificationPermissionPrompt";
import { useEnvironments } from "../../state/environments";
import { mobileGoatBotHomeEnvironmentIdAtom } from "../../state/goatBotHomeEnvironment";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

const QUIET_WINDOW_PRESETS = [
  { start: "22:00", end: "08:00" },
  { start: "23:00", end: "07:00" },
  { start: "21:00", end: "07:00" },
  { start: "00:00", end: "08:00" },
] as const;

const HELD_ESCALATION_PRESETS = [0, 15, 30, 60] as const;

function deviceTimeZone(): string | undefined {
  try {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return typeof tz === "string" && tz.length > 0 ? tz : undefined;
  } catch {
    return undefined;
  }
}

function asReadResult(value: unknown): Goat2NotificationSettingsReadResult | null {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsReadResult)
    : null;
}

function asUpdateResult(value: unknown): Goat2NotificationSettingsUpdateResult | null {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsUpdateResult)
    : null;
}

export function HostNotificationSettingsSection() {
  const gt = useSafeGT();
  const call = useAtomCommand(callGoat2NotificationsCommand, { reportFailure: false });
  const homeEnvironmentId = useAtomValue(mobileGoatBotHomeEnvironmentIdAtom);
  const { environments, presentationById } = useEnvironments();

  const targetEntry =
    (homeEnvironmentId !== null
      ? environments.find((item) => item.environmentId === homeEnvironmentId)
      : undefined) ??
    environments.find((item) => item.connection.phase === "connected") ??
    environments[0];

  const environmentId = targetEntry?.environmentId ?? null;
  const connected =
    environmentId !== null &&
    presentationById.get(environmentId)?.connection.phase === "connected";

  const [settings, setSettings] = useState<HostNotificationSettings | null>(null);
  const [canWrite, setCanWrite] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- reads host-owned notification settings from the paired computer over WS.
  useEffect(() => {
    if (environmentId === null || !connected) return;
    let active = true;
    void call({
      environmentId,
      input: { method: GOAT2_NOTIFICATIONS_METHODS.get },
    }).then((res) => {
      if (!active) return;
      const parsed = AsyncResult.isSuccess(res) ? asReadResult(res.value) : null;
      if (parsed?.ok) {
        setSettings(parsed.notifications);
        setCanWrite(parsed.canWrite);
        setError(null);
      }
    });
    return () => {
      active = false;
    };
  }, [call, connected, environmentId]);

  if (environmentId === null || !connected || settings === null) {
    return null;
  }

  const save = async (next: HostNotificationSettings) => {
    if (!canWrite || saving) return;
    const previous = settings;
    setSettings(next);
    setSaving(true);
    setError(null);
    // "Alerts from agents" (GoatBotLocalNotificationsSettings) saves agentScope on its own: keep the computer's
    // current value rather than the copy this section read when it opened, so this save never widens it again.
    const fresh = await call({ environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } });
    const current = AsyncResult.isSuccess(fresh) ? asReadResult(fresh.value) : null;
    if (!current?.ok) {
      setSaving(false);
      setSettings(previous);
      setError(gt("The computer did not save the setting."));
      return;
    }
    const { agentScope: _staleScope, ...rest } = next;
    const scope = current.notifications.agentScope;
    const patch: Goat2NotificationSettingsPatch = {
      notifications: scope === undefined ? rest : { ...rest, agentScope: scope },
    };
    const res = await call({
      environmentId,
      input: { method: GOAT2_NOTIFICATIONS_METHODS.update, payload: patch },
    });
    setSaving(false);
    const parsed = AsyncResult.isSuccess(res) ? asUpdateResult(res.value) : null;
    if (parsed?.ok) {
      setSettings(parsed.notifications);
      // These settings decide what reaches this phone; a phone that never asked would show none of it.
      void askForNotificationsIfNeverAsked().catch((cause) =>
        console.warn("Could not ask for notification permission", cause),
      );
    } else {
      setSettings(previous);
      setError(parsed?.message ?? gt("The computer did not save the setting."));
    }
  };

  const disabled = !canWrite || saving;
  const quietHours = settings.quietHours ?? { enabled: false, start: "22:00", end: "08:00" };
  const turnCompleteChoices: ReadonlyArray<{
    readonly value: TurnCompleteNotificationMode;
    readonly label: string;
  }> = [
    { value: "off", label: gt("Off") },
    { value: "unfocused", label: gt("When unfocused") },
    { value: "long_only", label: gt("Long runs only (1m+)") },
    { value: "always", label: gt("Always") },
  ];

  return (
    <>
      <SettingsSection title={gt("Delivery & quiet hours")}>
        {error ? (
          <Text accessibilityRole="alert" className="px-4 py-2 text-xs text-danger-foreground">
            {error}
          </Text>
        ) : null}
        <SettingsSwitchRow
          icon="moon"
          label={gt("Quiet hours")}
          subtitle={
            quietHours.enabled
              ? `${quietHours.start} – ${quietHours.end}`
              : gt("Mute non-urgent alerts during your scheduled quiet window.")
          }
          value={quietHours.enabled}
          disabled={disabled}
          onValueChange={(enabled) => {
            const timezone = quietHours.timezone ?? (enabled ? deviceTimeZone() : undefined);
            void save({
              ...settings,
              quietHours: {
                ...quietHours,
                enabled,
                ...(timezone !== undefined ? { timezone } : {}),
              },
            });
          }}
        />
        {quietHours.enabled ? (
          <>
            {QUIET_WINDOW_PRESETS.map((preset) => (
              <SettingsChoiceRow
                key={`${preset.start}-${preset.end}`}
                label={`${preset.start} – ${preset.end}`}
                selected={quietHours.start === preset.start && quietHours.end === preset.end}
                disabled={disabled}
                onPress={() =>
                  void save({
                    ...settings,
                    quietHours: { ...quietHours, start: preset.start, end: preset.end },
                  })
                }
              />
            ))}
            <SettingsSwitchRow
              icon="exclamationmark.circle"
              label={gt("Needs you bypasses quiet hours")}
              subtitle={gt("Still alert for approvals, questions, and sign-in codes.")}
              value={settings.muteExemptNeedsYou}
              disabled={disabled}
              onValueChange={(muteExemptNeedsYou) =>
                void save({ ...settings, muteExemptNeedsYou })
              }
            />
          </>
        ) : null}
        <SettingsSwitchRow
          icon="iphone"
          label={gt("Only notify phone when away")}
          subtitle={gt("Avoid buzzing your phone while you are actively using GOAT on desktop.")}
          value={settings.phoneOnlyWhenAway}
          disabled={disabled}
          onValueChange={(phoneOnlyWhenAway) => void save({ ...settings, phoneOnlyWhenAway })}
        />
      </SettingsSection>

      <SettingsSection title={gt("Finished turns")}>
        {turnCompleteChoices.map(({ value, label }) => (
          <SettingsChoiceRow
            key={value}
            label={label}
            selected={settings.turnCompleteMode === value}
            disabled={disabled}
            onPress={() => void save({ ...settings, turnCompleteMode: value })}
          />
        ))}
      </SettingsSection>

      <SettingsSection title={gt("Desktop grace before phone alert")}>
        {HELD_ESCALATION_PRESETS.map((seconds) => (
          <SettingsChoiceRow
            key={seconds}
            label={seconds === 0 ? gt("Immediate") : `${seconds}s`}
            selected={settings.heldEscalationSecs === seconds}
            disabled={disabled}
            onPress={() => void save({ ...settings, heldEscalationSecs: seconds })}
          />
        ))}
      </SettingsSection>
    </>
  );
}
