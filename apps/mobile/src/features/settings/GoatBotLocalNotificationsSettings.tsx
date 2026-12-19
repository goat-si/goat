import {
  GOAT2_NOTIFICATIONS_METHODS,
  type Goat2NotificationSettingsReadResult,
  type Goat2NotificationSettingsUpdateResult,
  type HostNotificationSettings,
} from "@goat2/client/notifications";
import { settlePromise } from "@goat2/client-runtime/state/runtime";
import { useAtomSet, useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useState } from "react";
import { Linking } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import { runtime } from "../../lib/runtime";
import { useNotificationPermissionStatus } from "../../lib/useNotificationPermissionStatus";
import { useEnvironments } from "../../state/environments";
import { mobileGoatBotHomeEnvironmentIdAtom } from "../../state/goatBotHomeEnvironment";
import {
  lockScreenPreviewOf,
  mobilePreferencesAtom,
  updateMobilePreferencesAtom,
} from "../../state/preferences";
import { useAtomCommand } from "../../state/use-atom-command";
import { callGoat2NotificationsCommand } from "../../state/hostNotificationSettingsReader";
import {
  requestAgentNotificationPermission,
  sendTestNotification,
} from "../agent-awareness/notificationPermissions";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

type AgentScope = NonNullable<HostNotificationSettings["agentScope"]>;

function readResult(value: unknown): Goat2NotificationSettingsReadResult | null {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsReadResult)
    : null;
}

function updateResult(value: unknown): Goat2NotificationSettingsUpdateResult | null {
  return typeof value === "object" && value !== null && "ok" in value
    ? (value as Goat2NotificationSettingsUpdateResult)
    : null;
}

/**
 * Which agents may alert at all, a setting of the paired computer (HostNotificationSettings.agentScope): the computer
 * applies it to pushes, this phone's alerts, the badge and desktop banners. Each save reads the computer's settings
 * first and changes only this field, so it never writes back an older copy of the others.
 */
function AgentAlertScopeSection() {
  const gt = useSafeGT();
  const call = useAtomCommand(callGoat2NotificationsCommand, { reportFailure: false });
  const homeEnvironmentId = useAtomValue(mobileGoatBotHomeEnvironmentIdAtom);
  const { environments, presentationById } = useEnvironments();
  const target =
    (homeEnvironmentId !== null
      ? environments.find((item) => item.environmentId === homeEnvironmentId)
      : undefined) ??
    environments.find((item) => item.connection.phase === "connected") ??
    environments[0];
  const environmentId = target?.environmentId ?? null;
  const connected =
    environmentId !== null && presentationById.get(environmentId)?.connection.phase === "connected";
  const [scope, setScope] = useState<AgentScope | null>(null);
  const [canWrite, setCanWrite] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- reads the paired computer's notification settings over WS.
  useEffect(() => {
    if (environmentId === null || !connected) return;
    let active = true;
    void call({ environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } }).then((res) => {
      const parsed = AsyncResult.isSuccess(res) ? readResult(res.value) : null;
      if (!active || !parsed?.ok) return;
      setScope(parsed.notifications.agentScope ?? "all_agents");
      setCanWrite(parsed.canWrite);
    });
    return () => {
      active = false;
    };
  }, [call, connected, environmentId]);

  if (environmentId === null || !connected || scope === null) return null;

  const save = async (next: AgentScope) => {
    if (!canWrite || saving || next === scope) return;
    const previous = scope;
    setScope(next);
    setSaving(true);
    setError(null);
    const fresh = await call({ environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } });
    const current = AsyncResult.isSuccess(fresh) ? readResult(fresh.value) : null;
    const res = current?.ok
      ? await call({
          environmentId,
          input: {
            method: GOAT2_NOTIFICATIONS_METHODS.update,
            payload: { notifications: { ...current.notifications, agentScope: next } },
          },
        })
      : null;
    const parsed = res !== null && AsyncResult.isSuccess(res) ? updateResult(res.value) : null;
    // The update reply echoes the request, and an older computer drops a key it does not know: read the setting back.
    const after = parsed?.ok
      ? await call({ environmentId, input: { method: GOAT2_NOTIFICATIONS_METHODS.get } })
      : null;
    const readBack = after !== null && AsyncResult.isSuccess(after) ? readResult(after.value) : null;
    setSaving(false);
    const saved = readBack?.ok ? (readBack.notifications.agentScope ?? "all_agents") : null;
    if (saved === next) {
      setScope(saved);
      return;
    }
    setScope(saved ?? previous);
    setError(
      saved !== null
        ? gt("Update this computer to choose which agents alert you.")
        : parsed?.ok === false
          ? parsed.message
          : gt("The computer did not save the setting."),
    );
  };
  const disabled = !canWrite || saving;

  return (
    <SettingsSection title={gt("Alerts from agents")}>
      {error ? (
        <Text accessibilityRole="alert" className="px-4 py-2 text-xs text-danger-foreground">
          {error}
        </Text>
      ) : null}
      <SettingsChoiceRow
        label={gt("All agents")}
        description={gt("Your threads, your bots and agents others share with you.")}
        selected={scope === "all_agents"}
        disabled={disabled}
        onPress={() => void save("all_agents")}
      />
      <SettingsChoiceRow
        label={gt("Only my agents")}
        description={gt("Only your own threads and your own bots.")}
        selected={scope === "owned_agents_only"}
        disabled={disabled}
        onPress={() => void save("owned_agents_only")}
      />
    </SettingsSection>
  );
}

export function GoatBotLocalNotificationsSettings() {
  const gt = useSafeGT();
  const [status, setStatus] = useNotificationPermissionStatus();
  const [requesting, setRequesting] = useState(false);
  const [testSent, setTestSent] = useState(false);
  const preferences = useAtomValue(mobilePreferencesAtom);
  const update = useAtomSet(updateMobilePreferencesAtom);
  const loaded = AsyncResult.isSuccess(preferences);
  const alertsOn = loaded && preferences.value.goatBotLocalAlerts !== false;
  const enabled = alertsOn && status === "enabled";
  const hideContent = lockScreenPreviewOf(preferences) !== "full";
  const toggle = async (value: boolean) => {
    if (!value) {
      update({ goatBotLocalAlerts: false });
      return;
    }
    setRequesting(true);
    const result = await settlePromise(() =>
      runtime.runPromise(requestAgentNotificationPermission),
    );
    setRequesting(false);
    if (result._tag === "Failure") {
      Dialog.alert(gt("Notifications unavailable"), gt("Could not request notification permission."));
    } else if (result.value.type === "granted") {
      setStatus("enabled");
      update({ goatBotLocalAlerts: true });
    } else if (result.value.type === "denied") {
      setStatus("disabled");
      Dialog.alert(
        gt("Notifications disabled"),
        gt("Allow notifications for GOAT in system settings."),
        [
          { text: gt("Cancel"), style: "cancel" },
          { text: gt("Open settings"), onPress: () => void Linking.openSettings() },
        ],
      );
    }
  };
  const sendTest = async () => {
    setTestSent(false);
    const result = await settlePromise(() =>
      sendTestNotification({
        title: gt("GOAT test notification"),
        body: gt("Alerts from your computers will look like this."),
      }),
    );
    if (result._tag === "Failure") {
      Dialog.alert(gt("Notifications unavailable"), gt("Could not send a test notification."));
      return;
    }
    setTestSent(true);
  };

  return (
    <>
    <SettingsSection title={gt("GOAT Bot")}>
      <SettingsSwitchRow
        icon="bell.badge"
        label={gt("Bot alerts on this device")}
        subtitle={gt("Show alerts from paired computers while GOAT is running.")}
        value={enabled}
        disabled={!loaded || requesting || status === "checking" || status === "unsupported"}
        onValueChange={(value) => void toggle(value)}
      />
      <SettingsSwitchRow
        icon="eye.slash"
        label={gt("Hide message content on lock screen")}
        subtitle={gt("Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews.")}
        value={hideContent}
        disabled={!loaded}
        onValueChange={(hide) => update({ goatBotLockScreenPreview: hide ? "safe_generic" : "full" })}
      />
      {status === "undetermined" ? (
        <SettingsRow
          icon="bell.badge"
          label={gt("Allow notifications")}
          value={gt("GOAT has not asked for notification permission on this device yet.")}
          valuePosition="below"
          disabled={requesting}
          onPress={() => void toggle(true)}
        />
      ) : null}
      {status === "disabled" ? (
        <SettingsRow
          icon="gearshape"
          label={gt("Open system notification settings")}
          value={gt(
            "Notifications are off in system settings. Enable them there and return here to refresh automatically.",
          )}
          valuePosition="below"
          onPress={() => void Linking.openSettings()}
        />
      ) : null}
      {enabled ? (
        <SettingsRow
          icon="bolt"
          label={gt("Send test notification")}
          {...(testSent ? { value: gt("Test notification sent."), valuePosition: "below" as const } : {})}
          onPress={() => void sendTest()}
        />
      ) : null}
    </SettingsSection>
    <AgentAlertScopeSection />
    </>
  );
}
