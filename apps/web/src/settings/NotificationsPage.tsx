// Settings › Notifications (P5-N): v1's notification rows (seam goat2/NotificationSettingsScreen.tsx) inside the v1
// boundary, wired to GOAT 2's notification preferences (notifications/prefs.ts) and machine-scoped host settings.
import { useState, useSyncExternalStore } from "react";
import { NotificationSettingsScreen, V1Boundary } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import type { BotAlerts } from "../notifications/cards.ts";
import { notificationPrefs } from "../notifications/prefs.ts";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import { SettingsScopeSentence } from "./settingsScope.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export const SETTINGS_NOTIFICATIONS_PATH = "/settings/notifications";

const VALID_BOT_ALERTS: ReadonlySet<string> = new Set(["needs_you", "needs_you_and_results", "off"]);

export function NotificationsSettingsMain() {
  const client = useClient();
  const prefs = useSyncExternalStore(notificationPrefs.subscribe, notificationPrefs.get, notificationPrefs.get);
  const {
    liveSettings: hostSettings,
    setLiveSettings,
    isRemoteScope,
    isAllEnvironments,
    savePatch,
  } = useScopedHostSettingsFeed({
    onReset: () => {
      setSaving(false);
      setError(null);
      setHostSaving(false);
      setHostError(null);
    },
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hostSaving, setHostSaving] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);
  useSettingsV1Location(SETTINGS_NOTIFICATIONS_PATH);
  const scopedBotAlerts: BotAlerts =
    (isRemoteScope || isAllEnvironments)
      ? (hostSettings?.goatBotAlerts && VALID_BOT_ALERTS.has(hostSettings.goatBotAlerts)
          ? (hostSettings.goatBotAlerts as BotAlerts)
          : "needs_you")
      : prefs.botAlerts;
  const scopedHostNotifications =
    (isRemoteScope || isAllEnvironments)
      ? (hostSettings?.notifications ?? undefined)
      : prefs.hostNotifications;
  return (
    <V1Boundary data-settings-page="notifications" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, height: "100%" }}>
      <div style={{ boxSizing: "border-box", marginInline: "auto", maxWidth: 720, padding: "12px 28px 0", width: "100%" }}>
        <SettingsScopeSentence compact />
      </div>
      <NotificationSettingsScreen
        threadAlerts={prefs.threadAlerts}
        onThreadAlertsChange={(value) => notificationPrefs.setThreadAlerts(value)}
        botAlerts={scopedBotAlerts}
        botAlertsSaving={saving}
        botAlertsStatus={error}
        onBotAlertsChange={(value) => {
          setSaving(true);
          setError(null);
          const pending = (isRemoteScope || isAllEnvironments)
            ? savePatch({ goatBotAlerts: value }).then((res) => {
                if (res.ok) setLiveSettings((prev) => (prev ? { ...prev, goatBotAlerts: value } : prev));
                return res.ok ? null : res.error;
              })
            : notificationPrefs.setBotAlerts(client, value);
          void pending.then((message) => {
            setSaving(false);
            setError(message);
          });
        }}
        {...(scopedHostNotifications ? { hostNotifications: scopedHostNotifications } : {})}
        hostNotificationsSaving={hostSaving}
        hostNotificationsStatus={hostError}
        onHostNotificationsChange={(value) => {
          setHostSaving(true);
          setHostError(null);
          const pending = (isRemoteScope || isAllEnvironments)
            ? savePatch({ notifications: value }).then((res) => (res.ok ? null : res.error))
            : notificationPrefs.setHostNotifications(client, value);
          void pending.then((message) => {
            setHostSaving(false);
            setHostError(message);
          });
        }}
      />
    </V1Boundary>
  );
}
